// Safe deterministic math expression parser & evaluator.
// Uses recursive-descent parsing over an explicit allowlist of operators and math functions.
// NEVER uses eval, new Function, or dynamic code execution.

type Token =
  | { type: "number"; value: number }
  | { type: "ident"; value: string }
  | { type: "op"; value: string }
  | { type: "paren"; value: "(" | ")" }
  | { type: "comma" };

const CONSTANTS: Record<string, number> = {
  pi: Math.PI,
  PI: Math.PI,
  e: Math.E,
  E: Math.E,
  tau: Math.PI * 2,
};

const FUNCTIONS: Record<string, (...args: number[]) => number> = {
  sin: (a) => Math.sin(a),
  cos: (a) => Math.cos(a),
  tan: (a) => Math.tan(a),
  asin: (a) => Math.asin(a),
  acos: (a) => Math.acos(a),
  atan: (a) => Math.atan(a),
  atan2: (a, b) => Math.atan2(a, b),
  sinh: (a) => Math.sinh(a),
  cosh: (a) => Math.cosh(a),
  tanh: (a) => Math.tanh(a),
  exp: (a) => Math.exp(a),
  log: (a, b) => (b === undefined ? Math.log(a) : Math.log(a) / Math.log(b)),
  ln: (a) => Math.log(a),
  log10: (a) => Math.log10(a),
  log2: (a) => Math.log2(a),
  sqrt: (a) => Math.sqrt(a),
  abs: (a) => Math.abs(a),
  floor: (a) => Math.floor(a),
  ceil: (a) => Math.ceil(a),
  round: (a) => Math.round(a),
  sign: (a) => Math.sign(a),
  min: (...args) => Math.min(...args),
  max: (...args) => Math.max(...args),
  pow: (a, b) => Math.pow(a, b),
  clamp: (v, lo, hi) => Math.min(Math.max(v, lo), hi),
};

const FUNCTION_ARITY: Record<string, { min: number; max: number }> = {
  sin: { min: 1, max: 1 },
  cos: { min: 1, max: 1 },
  tan: { min: 1, max: 1 },
  asin: { min: 1, max: 1 },
  acos: { min: 1, max: 1 },
  atan: { min: 1, max: 1 },
  atan2: { min: 2, max: 2 },
  sinh: { min: 1, max: 1 },
  cosh: { min: 1, max: 1 },
  tanh: { min: 1, max: 1 },
  exp: { min: 1, max: 1 },
  log: { min: 1, max: 2 },
  ln: { min: 1, max: 1 },
  log10: { min: 1, max: 1 },
  log2: { min: 1, max: 1 },
  sqrt: { min: 1, max: 1 },
  abs: { min: 1, max: 1 },
  floor: { min: 1, max: 1 },
  ceil: { min: 1, max: 1 },
  round: { min: 1, max: 1 },
  sign: { min: 1, max: 1 },
  min: { min: 2, max: Number.POSITIVE_INFINITY },
  max: { min: 2, max: Number.POSITIVE_INFINITY },
  pow: { min: 2, max: 2 },
  clamp: { min: 3, max: 3 },
};

function assertFunctionArity(fnName: string, argCount: number): void {
  const rule = FUNCTION_ARITY[fnName];
  if (!rule) {
    throw new Error(`Disallowed function: ${fnName}`);
  }
  if (argCount < rule.min || argCount > rule.max) {
    const expected =
      rule.min === rule.max
        ? `${rule.min}`
        : Number.isFinite(rule.max)
          ? `${rule.min}..${rule.max}`
          : `at least ${rule.min}`;
    throw new Error(`Function "${fnName}" expects ${expected} argument(s), got ${argCount}`);
  }
}

export type ExprNode =
  | { kind: "number"; value: number }
  | { kind: "var"; name: string }
  | { kind: "unary"; op: "+" | "-"; arg: ExprNode }
  | { kind: "binary"; op: "+" | "-" | "*" | "/" | "^" | "%"; left: ExprNode; right: ExprNode }
  | { kind: "call"; fn: string; args: ExprNode[] };

function tokenize(input: string): Token[] {
  const tokens: Token[] = [];
  let i = 0;
  while (i < input.length) {
    const ch = input[i];
    if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r") {
      i++;
      continue;
    }
    if ((ch >= "0" && ch <= "9") || (ch === "." && i + 1 < input.length && input[i + 1] >= "0" && input[i + 1] <= "9")) {
      let end = i;
      while (end < input.length && input[end] >= "0" && input[end] <= "9") {
        end++;
      }
      if (end < input.length && input[end] === ".") {
        end++;
        while (end < input.length && input[end] >= "0" && input[end] <= "9") {
          end++;
        }
      }
      if (end < input.length && input[end] === ".") {
        throw new Error(`Invalid number literal at position ${i}`);
      }
      if (end < input.length && (input[end] === "e" || input[end] === "E")) {
        end++;
        if (end < input.length && (input[end] === "+" || input[end] === "-")) {
          end++;
        }
        const expDigitsStart = end;
        while (end < input.length && input[end] >= "0" && input[end] <= "9") {
          end++;
        }
        if (end === expDigitsStart) {
          throw new Error(`Invalid exponent in number literal at position ${i}`);
        }
        if (
          end < input.length &&
          (input[end] === "." ||
            input[end] === "e" ||
            input[end] === "E" ||
            (input[end] >= "a" && input[end] <= "z") ||
            (input[end] >= "A" && input[end] <= "Z") ||
            input[end] === "_")
        ) {
          throw new Error(`Invalid decimal or trailing exponent at position ${i}`);
        }
      }
      const num = Number(input.slice(i, end));
      if (!Number.isFinite(num)) {
        throw new Error(`Invalid number literal at position ${i}`);
      }
      tokens.push({ type: "number", value: num });
      i = end;
      continue;
    }
    if ((ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_") {
      let end = i + 1;
      while (end < input.length) {
        const c = input[end];
        if ((c >= "a" && c <= "z") || (c >= "A" && c <= "Z") || (c >= "0" && c <= "9") || c === "_") {
          end++;
        } else {
          break;
        }
      }
      tokens.push({ type: "ident", value: input.slice(i, end) });
      i = end;
      continue;
    }
    if (ch === "(" || ch === ")") {
      tokens.push({ type: "paren", value: ch });
      i++;
      continue;
    }
    if (ch === ",") {
      tokens.push({ type: "comma" });
      i++;
      continue;
    }
    if (ch === "+" || ch === "-" || ch === "*" || ch === "/" || ch === "^" || ch === "%") {
      tokens.push({ type: "op", value: ch });
      i++;
      continue;
    }
    throw new Error(`Unsupported character "${ch}" at position ${i}`);
  }
  return tokens;
}

class Parser {
  private pos = 0;
  private readonly tokens: Token[];
  constructor(tokens: Token[]) {
    this.tokens = tokens;
  }

  private peek(): Token | undefined {
    return this.tokens[this.pos];
  }

  private consume(): Token | undefined {
    return this.tokens[this.pos++];
  }

  parse(): ExprNode {
    const node = this.parseAddSub();
    if (this.pos < this.tokens.length) {
      throw new Error(`Unexpected token at index ${this.pos}`);
    }
    return node;
  }

  private parseAddSub(): ExprNode {
    let left = this.parseMulDiv();
    while (true) {
      const tok = this.peek();
      if (tok?.type === "op" && (tok.value === "+" || tok.value === "-")) {
        this.consume();
        const right = this.parseMulDiv();
        left = { kind: "binary", op: tok.value, left, right };
      } else {
        break;
      }
    }
    return left;
  }

  private parseMulDiv(): ExprNode {
    let left = this.parseUnary();
    while (true) {
      const tok = this.peek();
      if (tok?.type === "op" && (tok.value === "*" || tok.value === "/" || tok.value === "%")) {
        this.consume();
        const right = this.parseUnary();
        left = { kind: "binary", op: tok.value, left, right };
      } else {
        break;
      }
    }
    return left;
  }

  private parseUnary(): ExprNode {
    const tok = this.peek();
    if (tok?.type === "op" && (tok.value === "+" || tok.value === "-")) {
      this.consume();
      const arg = this.parseUnary();
      return { kind: "unary", op: tok.value, arg };
    }
    return this.parsePower();
  }

  private parsePower(): ExprNode {
    const base = this.parsePrimary();
    const tok = this.peek();
    if (tok?.type === "op" && tok.value === "^") {
      this.consume();
      const exp = this.parseUnary();
      return { kind: "binary", op: "^", left: base, right: exp };
    }
    return base;
  }

  private parsePrimary(): ExprNode {
    const tok = this.peek();
    if (!tok) {
      throw new Error("Unexpected end of expression");
    }
    if (tok.type === "number") {
      this.consume();
      return { kind: "number", value: tok.value };
    }
    if (tok.type === "ident") {
      this.consume();
      const next = this.peek();
      if (next?.type === "paren" && next.value === "(") {
        if (!Object.prototype.hasOwnProperty.call(FUNCTIONS, tok.value)) {
          throw new Error(`Unknown function: ${tok.value}`);
        }
        this.consume(); // "("
        const args: ExprNode[] = [];
        const closeOrArg = this.peek();
        if (!(closeOrArg?.type === "paren" && closeOrArg.value === ")")) {
          while (true) {
            args.push(this.parseAddSub());
            const sep = this.peek();
            if (sep?.type === "comma") {
              this.consume();
              continue;
            }
            break;
          }
        }
        const close = this.consume();
        if (!(close?.type === "paren" && close.value === ")")) {
          throw new Error(`Expected closing parenthesis for ${tok.value}`);
        }
        assertFunctionArity(tok.value, args.length);
        return { kind: "call", fn: tok.value, args };
      }
      return { kind: "var", name: tok.value };
    }
    if (tok.type === "paren" && tok.value === "(") {
      this.consume();
      const inner = this.parseAddSub();
      const close = this.consume();
      if (!(close?.type === "paren" && close.value === ")")) {
        throw new Error("Unmatched opening parenthesis");
      }
      return inner;
    }
    throw new Error(`Unexpected token in expression`);
  }
}

export function compileExpression(expression: string): ExprNode {
  if (!expression || expression.length > 512) {
    throw new Error("Expression must be 1..512 characters");
  }
  const tokens = tokenize(expression);
  if (tokens.length === 0) {
    throw new Error("Empty expression");
  }
  return new Parser(tokens).parse();
}

export function evaluateAst(node: ExprNode, vars: Record<string, number>): number {
  switch (node.kind) {
    case "number":
      return node.value;
    case "var": {
      if (Object.prototype.hasOwnProperty.call(vars, node.name)) {
        return vars[node.name];
      }
      if (Object.prototype.hasOwnProperty.call(CONSTANTS, node.name)) {
        return CONSTANTS[node.name];
      }
      throw new Error(`Undefined variable: ${node.name}`);
    }
    case "unary": {
      const v = evaluateAst(node.arg, vars);
      return node.op === "-" ? -v : v;
    }
    case "binary": {
      const l = evaluateAst(node.left, vars);
      const r = evaluateAst(node.right, vars);
      switch (node.op) {
        case "+":
          return l + r;
        case "-":
          return l - r;
        case "*":
          return l * r;
        case "/":
          return r === 0 ? Number.NaN : l / r;
        case "%":
          return r === 0 ? Number.NaN : l % r;
        case "^":
          return Math.pow(l, r);
      }
      break;
    }
    case "call": {
      if (!Object.prototype.hasOwnProperty.call(FUNCTIONS, node.fn)) {
        throw new Error(`Disallowed function: ${node.fn}`);
      }
      assertFunctionArity(node.fn, node.args.length);
      const fn = FUNCTIONS[node.fn];
      const evaluatedArgs = node.args.map((arg) => evaluateAst(arg, vars));
      return fn(...evaluatedArgs);
    }
  }
  return Number.NaN;
}

export function evaluateExpression(expression: string, vars: Record<string, number>): number {
  const ast = compileExpression(expression);
  return evaluateAst(ast, vars);
}
