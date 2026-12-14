// Tokenises text with the TextMate grammar, the way VS Code does, and
// checks the scopes. Run with `npm test`.

const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const oniguruma = require("vscode-oniguruma");
const textmate = require("vscode-textmate");

const root = path.join(__dirname, "..");

async function main() {
  const wasm = fs.readFileSync(require.resolve("vscode-oniguruma/release/onig.wasm"));
  await oniguruma.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength));
  const registry = new textmate.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns) => new oniguruma.OnigScanner(patterns),
      createOnigString: (text) => new oniguruma.OnigString(text),
    }),
    loadGrammar: async () =>
      textmate.parseRawGrammar(fs.readFileSync(path.join(root, "syntaxes/wql.tmLanguage.json"), "utf8"), "wql.json"),
  });
  const grammar = await registry.loadGrammar("source.wql");

  // Every token of `text` as [text, innermost scope].
  const scopes = (text) => {
    let state = textmate.INITIAL;
    const out = [];
    for (const line of text.split("\n")) {
      const result = grammar.tokenizeLine(line, state);
      state = result.ruleStack;
      for (const token of result.tokens) {
        const word = line.slice(token.startIndex, token.endIndex);
        if (word.trim()) out.push([word, token.scopes[token.scopes.length - 1]]);
      }
    }
    return out;
  };
  const scopeOf = (text, word) => {
    const found = scopes(text).find(([w]) => w === word);
    assert.ok(found, `no token ${JSON.stringify(word)} in ${JSON.stringify(text)}`);
    return found[1];
  };

  const line = 'struct User { 3: posts(1: first u32 = 10, 2: order Order = newest, 3: q string = "a\\"b") [Post]? } // done';
  const expected = {
    struct: "keyword.declaration.wql",
    User: "entity.name.type.wql",
    3: "constant.numeric.id.wql",
    posts: "variable.other.member.wql",
    first: "variable.other.member.wql",
    u32: "support.type.primitive.wql",
    10: "constant.numeric.wql",
    Order: "entity.name.type.wql",
    newest: "variable.other.enummember.wql",
    '\\"': "constant.character.escape.wql",
    Post: "entity.name.type.wql",
    "?": "keyword.operator.nullable.wql",
    "// done": "comment.line.double-slash.wql",
  };
  for (const [word, scope] of Object.entries(expected)) assert.strictEqual(scopeOf(line, word), scope, word);

  assert.strictEqual(scopeOf("query { 1: me User }", "query"), "keyword.declaration.wql");
  assert.strictEqual(scopeOf("subscription { 1: joined User }", "subscription"), "keyword.declaration.wql");
  assert.strictEqual(scopeOf("union Hit { 1: User }", "User"), "entity.name.type.wql");
  assert.strictEqual(scopeOf("input F { 1: on bool = true }", "true"), "constant.language.wql");
  // A string does not run past its line, and `//` inside one is not a comment.
  assert.strictEqual(scopeOf('1: a string = "x // y"', "x // y"), "string.quoted.double.wql");
  assert.strictEqual(scopeOf('1: a string = "open\n2: b u32', "u32"), "support.type.primitive.wql");

  // Nothing in the repository's own schemas is left unscoped.
  for (const file of ["example/schema.wql", "example-code-first/api/schema.wql"]) {
    const text = fs.readFileSync(path.join(root, "../..", file), "utf8");
    const bare = scopes(text).filter(([word, scope]) => scope === "source.wql" && /[A-Za-z0-9]/.test(word));
    assert.deepStrictEqual(bare, [], file);
  }
  console.log("grammar: ok");
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
