import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import type { TauriCommandCall } from "./generated/commandRegistry";

// A union of tuples keeps the command and its arguments correlated even
// when the caller supplies only the response type parameter.
export function invokeCommand<T>(...[cmd, args]: TauriCommandCall): Promise<T> {
  return args === undefined ? tauriInvoke<T>(cmd) : tauriInvoke<T>(cmd, args);
}
