import { describe, expect, it } from "vitest";
import { evaluateAst, evaluateExpression } from "../shared/safeExpr";

describe("safeExpr deterministic math evaluator", () => {
  it("evaluates arithmetic with standard precedence and power associativity", () => {
    expect(evaluateExpression("2 + 3 * 4", {})).toBe(14);
    expect(evaluateExpression("(2 + 3) * 4", {})).toBe(20);
    expect(evaluateExpression("2 ^ 3 ^ 2", {})).toBe(512);
    expect(evaluateExpression("-3 + 5", {})).toBe(2);
  });

  it("evaluates variables, constants, and math functions", () => {
    const val = evaluateExpression("A * exp(-zeta * omega * t) * cos(omega * t)", {
      A: 2,
      zeta: 0,
      omega: 1,
      t: 0,
    });
    expect(val).toBeCloseTo(2, 6);
    expect(evaluateExpression("sin(pi / 2)", {})).toBeCloseTo(1, 6);
    expect(evaluateExpression("clamp(x, 0, 10)", { x: 15 })).toBe(10);
  });

  it("rejects arbitrary code injection and unknown functions", () => {
    const payloads = [
      "eval('1+1')",
      "Function('return 1')()",
      "window.alert(1)",
      "process.exit(1)",
      "constructor",
      "1; alert(1)",
      "x = 5",
      "[1, 2]",
    ];
    for (const payload of payloads) {
      expect(() => evaluateExpression(payload, { x: 1 })).toThrow();
    }
  });

  it("rejects prototype property calls in evaluateAst", () => {
    expect(() => evaluateAst({ kind: "call", fn: "toString", args: [] }, {})).toThrow(
      "Disallowed function",
    );
    expect(() => evaluateAst({ kind: "call", fn: "constructor", args: [] }, {})).toThrow(
      "Disallowed function",
    );
  });

  it("rejects decimal exponents and malformed scientific literals", () => {
    for (const bad of ["1e2.5", "1.5e2.5", "1e", "1e+", "1e-", "1.2.3", "1e2e3"]) {
      expect(() => evaluateExpression(bad, {})).toThrow();
    }
    expect(evaluateExpression("1.5e2 + 2e-1", {})).toBeCloseTo(150.2, 6);
  });

  it("enforces function arity at compile time and AST evaluation time", () => {
    for (const badArity of ["sin()", "sin(1, 2)", "pow(2)", "pow(2, 3, 4)", "clamp(1, 2)", "min(1)", "min()"]) {
      expect(() => evaluateExpression(badArity, {})).toThrow(/expects .* argument/);
    }
    expect(evaluateExpression("log(e)", {})).toBeCloseTo(1, 6);
    expect(evaluateExpression("log(100, 10)", {})).toBeCloseTo(2, 6);
    expect(evaluateExpression("min(4, 2, 9)", {})).toBe(2);
    expect(evaluateExpression("max(4, 2, 9)", {})).toBe(9);
    expect(() =>
      evaluateAst({ kind: "call", fn: "sqrt", args: [] }, {}),
    ).toThrow(/expects 1 argument/);
  });
});
