# Rob for VS Code

Colors for `.rob` files, and for the ` ```rob ` blocks in Markdown. It also closes brackets and
quotes, and comments lines with the shortcut of the editor.

With the `rob` command, it also:

- underlines the errors while you type, also those of the other files of the project;
- corrects an error with one of the fixes of the compiler, from the light bulb;
- completes the names, with the members after a dot, and shows the parameters of a call;
- shows the declaration and the comments of a name under the mouse, also those of the standard library;
- goes to the declaration of a name (`F12`), and lists where it is used (`Shift+F12`);
- renames it everywhere (`F2`), unless the program would no longer mean the same thing;
- shows the outline of the file;
- formats the file when you save it. `"[rob]": { "editor.formatOnSave": false }` stops this.

The setting `rob.path` says where the command is, if it is not in your `PATH`.

It is not on the marketplace yet. Each [release](https://github.com/ErwanHeschung/roblang/releases) has
a `rob.vsix`, that `code --install-extension rob.vsix` installs. To make it from this folder:

```sh
npm install
npx @vscode/vsce package --skip-license
code --install-extension rob-0.1.0.vsix
```

To work on it, open this folder in VS Code and press `F5`: a second window opens with the extension.
Code between `// region` and `// endregion` can be folded.

The colors come from `syntaxes/rob.tmLanguage.json`, a TextMate grammar that other editors can read
too. The rest comes from `rob lsp`, which speaks the
[language server protocol](https://microsoft.github.io/language-server-protocol/), like many other
editors.
