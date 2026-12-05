import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import Ajv from "ajv";
import { describe, expect, it } from "vitest";
import {
  COMPARISON_TABLE_SAMPLE,
  CONCEPT_MAP_SAMPLE,
  FLASHCARDS_SAMPLE,
  MINDMAP_SAMPLE,
  PARAM_EXPLORER_SAMPLE,
  QUIZ_SAMPLE,
  STEP_DERIVATION_SAMPLE,
  TEMPLATE_SLUGS,
  TIMELINE_SAMPLE,
  type TemplateSlug,
} from "../index";

const SCHEMAS_DIR = resolve(process.cwd(), "schemas");

const SAMPLE_BY_SLUG: Record<TemplateSlug, unknown> = {
  flashcards: FLASHCARDS_SAMPLE,
  quiz: QUIZ_SAMPLE,
  "concept-map": CONCEPT_MAP_SAMPLE,
  timeline: TIMELINE_SAMPLE,
  "step-derivation": STEP_DERIVATION_SAMPLE,
  "param-explorer": PARAM_EXPLORER_SAMPLE,
  "comparison-table": COMPARISON_TABLE_SAMPLE,
  mindmap: MINDMAP_SAMPLE,
};

describe("Interactive template JSON Schemas", () => {
  const ajv = new Ajv({ allErrors: true, strict: false });

  it.each(TEMPLATE_SLUGS)("schema for %s is valid and validates its sample data", (slug) => {
    const schemaPath = resolve(SCHEMAS_DIR, `${slug}.schema.json`);
    const schema = JSON.parse(readFileSync(schemaPath, "utf8")) as Record<string, unknown>;

    expect(schema.$schema).toBe("http://json-schema.org/draft-07/schema#");
    expect(schema.type).toBe("object");

    const validate = ajv.compile(schema);
    const valid = validate(SAMPLE_BY_SLUG[slug]);
    expect(validate.errors).toBeNull();
    expect(valid).toBe(true);
  });

  it("rejects invalid payloads against schemas", () => {
    const schema = JSON.parse(
      readFileSync(resolve(SCHEMAS_DIR, "flashcards.schema.json"), "utf8"),
    ) as Record<string, unknown>;
    const validate = ajv.getSchema(String(schema.$id)) ?? ajv.compile(schema);
    expect(validate({ title: "Empty", cards: [] })).toBe(false);
  });
});
