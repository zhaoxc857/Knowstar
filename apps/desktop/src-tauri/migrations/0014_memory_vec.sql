-- KnowStar P1-3: Semantic Agent Memory Vector Index (RAG 2.0)
CREATE VIRTUAL TABLE IF NOT EXISTS memory_vec USING vec0(
  memory_id TEXT PRIMARY KEY,
  scope_kind TEXT,
  scope_id TEXT,
  embedding float[1024] distance_metric=cosine
);
