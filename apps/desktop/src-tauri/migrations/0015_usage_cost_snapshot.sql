-- Preserve the best available attribution for pre-migration usage, even if
-- a provider is later edited or removed. New rows also store the cost at use.
ALTER TABLE llm_usage ADD COLUMN provider_kind TEXT;
ALTER TABLE llm_usage ADD COLUMN estimated_cny REAL;
UPDATE llm_usage SET provider_kind = (
    SELECT kind FROM provider WHERE provider.id = llm_usage.provider_id
);
