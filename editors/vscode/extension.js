// The VS Code side of wireql: starts `wireql-lsp` for .wql files. All the
// language knowledge is in the server (crates/wireql-lsp); highlighting is
// the TextMate grammar in syntaxes/.

const vscode = require("vscode");
const { LanguageClient, TransportKind } = require("vscode-languageclient/node");

/** @type {LanguageClient | undefined} */
let client;

async function start() {
  const command = vscode.workspace.getConfiguration("wireql").get("server.path") || "wireql-lsp";
  client = new LanguageClient(
    "wireql",
    "wireql",
    { command, transport: TransportKind.stdio },
    { documentSelector: [{ language: "wql" }] },
  );
  try {
    await client.start();
  } catch (error) {
    client = undefined;
    // Highlighting works without the server; say how to get the rest.
    vscode.window.showWarningMessage(
      `wireql: could not start "${command}" (${error.message}). ` +
        "Install it with `cargo install --path crates/wireql-lsp`, or set wireql.server.path.",
    );
  }
}

async function stop() {
  const running = client;
  client = undefined;
  if (running) await running.stop();
}

async function activate(context) {
  context.subscriptions.push(
    vscode.commands.registerCommand("wireql.restartServer", async () => {
      await stop();
      await start();
    }),
    vscode.workspace.onDidChangeConfiguration(async (event) => {
      if (event.affectsConfiguration("wireql.server.path")) {
        await stop();
        await start();
      }
    }),
  );
  await start();
}

module.exports = { activate, deactivate: stop };
