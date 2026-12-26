// Starts `rob lsp`, which finds the errors and formats the code.

const { commands, window, workspace } = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

async function start() {
    const command = workspace.getConfiguration("rob").get("path");
    client = new LanguageClient(
        "rob",
        "Rob",
        { command, args: ["lsp"] },
        {
            documentSelector: [{ scheme: "file", language: "rob" }],
            // Another program can change the files of the project.
            synchronize: { fileEvents: workspace.createFileSystemWatcher("**/{*.rob,rob.toml}") },
        },
    );
    try {
        await client.start();
    } catch {
        client = undefined;
        const change = "Change the path";
        const answer = await window.showWarningMessage(
            `Rob cannot show errors: '${command} lsp' does not start. Is 'rob' installed and up to date?`,
            change,
        );
        if (answer === change) {
            commands.executeCommand("workbench.action.openSettings", "rob.path");
        }
    }
}

async function stop() {
    const old = client;
    client = undefined;
    await old?.dispose();
}

exports.activate = (context) => {
    const restart = async () => {
        await stop();
        await start();
    };
    context.subscriptions.push(
        commands.registerCommand("rob.restart", restart),
        workspace.onDidChangeConfiguration((change) => {
            if (change.affectsConfiguration("rob.path")) {
                restart();
            }
        }),
    );
    // The colors do not wait for it.
    start();
};

exports.deactivate = stop;
