use super::tests::python_script_command;
use super::*;
use serde_json::json;
use tokio::time::timeout;

const LIMIT: Duration = Duration::from_secs(5);
const STALL: &str = r#"
import json, os, sys, time
for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    if req["method"] == "ping":
        print(json.dumps({"id":rid,"result":{"version":"ok","python":"3"}}))
    elif req["method"] == "crash":
        os._exit(1)
    else:
        print(json.dumps({"method":"progress","params":{"id":rid,"stage":"busy","done":0,"total":1}}))
        time.sleep(15)
"#;

fn manager() -> Arc<SidecarManager> {
    Arc::new(SidecarManager::with_command_builder(Box::new(|| {
        Ok(python_script_command(STALL))
    })))
}

async fn start_stalled_rpc(mgr: &Arc<SidecarManager>) -> tokio::task::JoinHandle<AppResult<Value>> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mgr = Arc::clone(mgr);
    let task = tokio::spawn(async move {
        mgr.call_with_options("parse", json!({}), Duration::from_secs(30), Some(tx))
            .await
    });
    timeout(LIMIT, rx.recv()).await.unwrap().unwrap();
    task
}

#[tokio::test]
async fn cancelling_last_rpc_retires_hung_worker_and_allows_restart() {
    let mgr = manager();
    let task = start_stalled_rpc(&mgr).await;
    let epoch = mgr.embed_cache_epoch();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(mgr.embed_cache_epoch() > epoch);
    assert_eq!(
        timeout(LIMIT, mgr.ping()).await.unwrap().unwrap().version,
        "ok"
    );
}

#[tokio::test]
async fn blocked_pipe_write_has_deadline_and_does_not_poison_next_request() {
    let mgr = manager();
    let stalled = start_stalled_rpc(&mgr).await;
    let error = timeout(
        LIMIT,
        mgr.call_with_options(
            "embed",
            json!({"texts": ["x".repeat(2 * 1024 * 1024)]}),
            Duration::from_millis(100),
            None,
        ),
    )
    .await
    .expect("stdin write was not bounded by the RPC timeout")
    .unwrap_err();
    assert_eq!(error.code, "sidecar_unavailable");
    assert!(error.message.contains("timed out"));
    // The stream may contain a partial JSON line, so this generation is unusable.
    let pending_error = timeout(LIMIT, stalled).await.unwrap().unwrap().unwrap_err();
    assert_eq!(pending_error.code, "sidecar_unavailable");
    assert_eq!(
        timeout(LIMIT, mgr.ping()).await.unwrap().unwrap().version,
        "ok"
    );
}

#[tokio::test]
async fn unexpected_exit_invalidates_cache_before_next_call_and_restarts() {
    let mgr = manager();
    timeout(LIMIT, mgr.ping()).await.unwrap().unwrap();
    let epoch = mgr.embed_cache_epoch();
    let err = timeout(LIMIT, mgr.call("crash", json!({})))
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(err.code, "sidecar_unavailable");
    assert!(mgr.embed_cache_epoch() > epoch);
    assert_eq!(
        timeout(LIMIT, mgr.ping()).await.unwrap().unwrap().version,
        "ok"
    );
}

#[tokio::test]
async fn stale_reader_cannot_complete_or_report_progress_for_replacement() {
    // Keep an old reader alive until the replacement has accepted its first RPC.
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let finish = dir.path().join("finish");
    let mgr = Arc::new(SidecarManager::with_command_builder(Box::new({
        let old = std::sync::atomic::AtomicBool::new(true);
        let finish = finish.clone();
        move || {
            let script = if old.swap(false, Ordering::Relaxed) {
                r#"
from pathlib import Path
import sys, time
while not Path(sys.argv[1]).exists(): time.sleep(0.01)
print('{"method":"progress","params":{"id":1,"stage":"old","done":1,"total":1}}')
print('{"id":1,"result":"old"}')
"#
            } else {
                r#"
from pathlib import Path
import sys, time
sys.stdin.readline()
Path(sys.argv[1]).touch()
while not Path(sys.argv[2]).exists(): time.sleep(0.01)
print('{"id":1,"result":"new"}')
"#
            };
            let mut cmd = python_script_command(script);
            cmd.arg(&ready).arg(&finish);
            Ok(cmd)
        }
    })));
    let mut stale = mgr.spawn_locked().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let rpc = tokio::spawn(async move {
        mgr.call_with_options("parse", json!({}), LIMIT, Some(tx))
            .await
    });
    timeout(LIMIT, stale.child.wait()).await.unwrap().unwrap();
    std::fs::write(finish, "").unwrap();
    assert_eq!(timeout(LIMIT, rpc).await.unwrap().unwrap().unwrap(), "new");
    assert!(rx.recv().await.is_none(), "old progress leaked");
}

#[tokio::test]
async fn cancelling_one_rpc_does_not_interrupt_a_sibling() {
    let script = r#"
import sys,json
for i in range(2):
    rid = json.loads(sys.stdin.readline())["id"]
    print(json.dumps({"method":"progress","params":{"id":rid,"stage":"busy","done":0,"total":1}}))
sys.stdin.readline()
print('{"id":1,"result":"completed"}')
print('{"id":3,"result":"ok"}')
"#;
    let mgr = Arc::new(SidecarManager::with_command_builder(Box::new(move || {
        Ok(python_script_command(script))
    })));
    let first = start_stalled_rpc(&mgr).await;
    let second = start_stalled_rpc(&mgr).await;
    second.abort();
    assert!(second.await.unwrap_err().is_cancelled());
    assert_eq!(
        timeout(LIMIT, mgr.call("continue", json!({})))
            .await
            .unwrap()
            .unwrap(),
        "ok"
    );
    assert_eq!(
        timeout(LIMIT, first).await.unwrap().unwrap().unwrap(),
        "completed"
    );
}
