// Parses every .wql file in the repository and fails if the grammar
// produces an error node for any of them.
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "../..");
const skip = new Set(["target", "node_modules", ".git", ".flow"]);

function find(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (skip.has(entry.name)) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) find(full, out);
    else if (entry.name.endsWith(".wql")) out.push(full);
  }
  return out;
}

const files = find(root);
let failed = 0;
for (const file of files) {
  try {
    execFileSync("npx", ["tree-sitter", "parse", "--quiet", file], { cwd: __dirname, stdio: "pipe" });
    console.log(`ok    ${path.relative(root, file)}`);
  } catch (error) {
    failed += 1;
    console.log(`ERROR ${path.relative(root, file)}\n${error.stdout}`);
  }
}
if (files.length === 0 || failed > 0) process.exit(1);
