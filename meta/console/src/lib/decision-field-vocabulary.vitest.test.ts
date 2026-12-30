/** The Console's correction tokens must follow the gateway's closed enums. */
import ts from "typescript";
import { assert, describe, expect, it, vi } from "vitest";

import { questionSetRefusal } from "../../../packages/console-core/src/pending-questions";

type WireVariant = { token: string; questionId: boolean };

/** Read the serde shape these two enums use, refusing an unread shape rather
 * than silently treating a new attribute as the old wire spelling. This is a
 * source contract because these private enums have no generated wire schema. */
function wireVariants(source: string, name: string, tag?: string): WireVariant[] {
  // Keep quoted attribute values while removing line and block comments.
  const clean = source.replace(/"(?:\\.|[^"\\])*"|\/\/[^\n]*|\/\*[\s\S]*?\*\//g,
    (part) => part.startsWith('"') ? part : " ");
  const declarations = [...clean.matchAll(new RegExp(`\\bpub\\s*\\(\\s*crate\\s*\\)\\s+enum\\s+${name}\\s*\\{`, "g"))];
  assert.equal(declarations.length, 1, `${name}: expected exactly one declaration`);
  const declaration = declarations[0]!;
  const attributes = /((?:#\[[^\]]*\]\s*)+)$/.exec(clean.slice(0, declaration.index))?.[1] ?? "";
  const serde = [...attributes.matchAll(/#\[\s*serde\s*\(([^)]*)\)\s*\]/g)];
  assert.equal(serde.length, 1, `${name}: expected one serde attribute`);
  assert.equal(attributes.replace(/#\[\s*derive\s*\([^)]*\)\s*\]/g, "").replace(serde[0]![0], "").trim(), "",
    `${name}: unread enum attribute`);
  const settings = serde[0]![1]!.split(",").map((part) => part.replace(/\s/g, "")).filter(Boolean);
  assert.deepEqual(settings.sort(), ['rename_all="snake_case"', ...(tag ? [`tag="${tag}"`] : [])].sort(),
    `${name}: unread serde representation`);

  const start = declaration.index! + declaration[0].length;
  let end = start;
  for (let depth = 1; depth > 0; end += 1) {
    assert.ok(end < clean.length, `${name}: unclosed enum`);
    if (clean[end] === "{") depth += 1;
    if (clean[end] === "}") depth -= 1;
  }
  let body = clean.slice(start, end - 1).trim();
  const variants: WireVariant[] = [];
  while (body) {
    // Unit variants and the question-id payload, with an optional explicit
    // serde rename. Other attributes or payload shapes need a reader update.
    const variant = /^(?:#\[\s*serde\s*\(\s*rename\s*=\s*"([a-z][a-z0-9_]*)"\s*\)\s*\]\s*)?([A-Z][A-Za-z0-9_]*)(\s*\{\s*question_id\s*:\s*String\s*,?\s*\})?\s*(?:,|$)/.exec(body);
    assert.ok(variant, `${name}: unread variant ${body.slice(0, 100)}`);
    const token = variant[1] ?? variant[2]!.replace(/[A-Z]/g, (letter, index: number) => `${index ? "_" : ""}${letter.toLowerCase()}`);
    variants.push({ token, questionId: variant[3] !== undefined });
    body = body.slice(variant[0].length).trim();
  }
  assert.ok(variants.length > 0, `${name}: no variants`);
  assert.equal(new Set(variants.map(({ token }) => token)).size, variants.length, `${name}: duplicate wire token`);
  return variants;
}

/** Read the actual membership initializer, without exporting implementation
 * details from production code or matching its whitespace/quote style. */
function setTokens(source: string, name: string): string[] {
  const parsed = ts.createSourceFile("pending-questions.ts", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS);
  const declarations: ts.VariableDeclaration[] = [];
  const visit = (node: ts.Node) => {
    if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name) && node.name.text === name) declarations.push(node);
    ts.forEachChild(node, visit);
  };
  visit(parsed);
  assert.equal(declarations.length, 1, `${name}: expected exactly one declaration`);
  const initializer = declarations[0]!.initializer;
  if (!initializer || !ts.isNewExpression(initializer) || !ts.isIdentifier(initializer.expression)
    || initializer.expression.text !== "Set") throw new Error(`${name}: expected a Set initializer`);
  assert.equal(initializer.arguments?.length, 1, `${name}: expected one Set argument`);
  const argument = initializer.arguments![0]!;
  if (!ts.isArrayLiteralExpression(argument)) throw new Error(`${name}: expected a literal membership list`);
  const tokens = argument.elements.map((element) => {
    if (!ts.isStringLiteral(element)) throw new Error(`${name}: unread membership expression`);
    return element.text;
  });
  // Set membership is independent of order and repeated literals.
  return [...new Set(tokens)].sort();
}

// Vite's raw modules read the checkout sources without giving the browser
// test program additional Node ambient declarations.
const { default: gatewaySource } = await vi.importActual<{ default: string }>("../../../crates/meerkat-meta/src/ask_user/decide_field.rs?raw");
const { default: consoleSource } = await vi.importActual<{ default: string }>("../../../packages/console-core/src/pending-questions.ts?raw");

function refusal(field: unknown, reason: unknown, code = -32602, kind = "decision_field_invalid") {
  return questionSetRefusal({ rpcError: { code, message: "Correct the named field.", data: { kind, field, reason } } });
}

describe("Console correction vocabulary follows the Rust wire enums", () => {
  it("has exactly the gateway's ordinary fields and reasons", () => {
    const fields = wireVariants(gatewaySource, "DecideField", "name");
    const reasons = wireVariants(gatewaySource, "DecideFieldReason");
    expect(reasons.every((variant) => !variant.questionId)).toBe(true);
    expect(setTokens(consoleSource, "REFUSED_FIELDS"))
      .toEqual(fields.filter((variant) => !variant.questionId).map(({ token }) => token).sort());
    expect(setTokens(consoleSource, "FIELD_REASONS"))
      .toEqual(reasons.map(({ token }) => token).sort());
  });

  it("reads every Rust field and reason through the real refusal parser", () => {
    for (const field of wireVariants(gatewaySource, "DecideField", "name")) {
      for (const { token: reason } of wireVariants(gatewaySource, "DecideFieldReason")) {
        const result = refusal({ name: field.token, ...(field.questionId ? { question_id: "region" } : {}) }, reason);
        expect(result, `${field.token}/${reason}`).toMatchObject({ kind: "field_invalid", reason });
        expect(result?.field).toEqual({ name: field.token, ...(field.questionId ? { questionId: "region" } : {}) });
      }
    }
  });

  it("keeps unknown tokens and other RPC errors outside field correction", () => {
    const fields = wireVariants(gatewaySource, "DecideField", "name");
    const reasons = wireVariants(gatewaySource, "DecideFieldReason");
    const ordinary = fields.find((field) => !field.questionId)!;
    const knownField = { name: ordinary.token };
    const knownReason = reasons[0]!.token;
    const unknown = (tokens: string[]) => {
      let token = "future_contract_token";
      while (tokens.includes(token)) token += "_next";
      return token;
    };
    for (const [field, reason] of [
      [{ name: unknown(fields.map(({ token }) => token)) }, knownReason],
      [knownField, unknown(reasons.map(({ token }) => token))],
    ]) {
      const result = refusal(field, reason);
      expect(result).toMatchObject({ kind: "not_accepted", detail: "Correct the named field." });
      expect(result?.field).toBeUndefined();
      expect(result?.reason).toBeUndefined();
    }
    expect(refusal(knownField, knownReason, -32603)?.kind).not.toBe("field_invalid");
    expect(refusal(knownField, knownReason, -32602, "other_refusal")?.kind).not.toBe("field_invalid");
  });
});

describe("vocabulary source readers", () => {
  const rust = `
    #[derive(Serialize)]
    #[serde(tag = "name", rename_all = "snake_case")]
    pub(crate) enum Example {
      /// This comment is not another Variant.
      FirstField,
      #[serde(rename = "renamed_field")]
      SecondField,
      Answer { question_id: String },
    }
  `;

  it("reads explicit serde renames and payloads without depending on formatting", () => {
    const expected = [
      { token: "first_field", questionId: false },
      { token: "renamed_field", questionId: false },
      { token: "answer", questionId: true },
    ];
    expect(wireVariants(rust, "Example", "name")).toEqual(expected);
    const reformatted = rust.replace(/\/\/\/[^\n]*/g, "/* a harmless comment */").replace(/\s+/g, " ");
    expect(wireVariants(reformatted, "Example", "name")).toEqual(expected);
    expect(wireVariants(rust.replace('"renamed_field"', '"changed_wire_name"'), "Example", "name")[1]?.token)
      .toBe("changed_wire_name");
  });

  it("fails loudly on missing declarations or unread serde shapes", () => {
    expect(() => wireVariants(rust, "Missing", "name")).toThrow(/exactly one declaration/);
    expect(() => wireVariants(rust + rust, "Example", "name")).toThrow(/exactly one declaration/);
    expect(() => wireVariants(rust.replace("snake_case", "camelCase"), "Example", "name")).toThrow(/serde representation/);
    expect(() => wireVariants(rust.replace('tag = "name"', 'tag = "kind"'), "Example", "name")).toThrow(/serde representation/);
    expect(() => wireVariants(rust.replace('rename = "renamed_field"', "skip"), "Example", "name")).toThrow(/unread variant/);
  });

  it("reads Set membership across comments, quote styles, order and duplicates", () => {
    expect(setTokens('const TOKENS: ReadonlySet<string> = new Set(["second", /* note */ \'first\', "second"]);', "TOKENS"))
      .toEqual(["first", "second"]);
    expect(setTokens('const TOKENS = new Set(["first", "second", "extra"]);', "TOKENS"))
      .toEqual(["extra", "first", "second"]);
    expect(() => setTokens('const TOKENS = new Set([...OTHER]);', "TOKENS")).toThrow(/unread membership/);
    expect(() => setTokens('const TOKENS = factory();', "TOKENS")).toThrow(/Set initializer/);
    expect(() => setTokens('const OTHER = new Set(["first"]);', "TOKENS")).toThrow(/exactly one declaration/);
  });
});
