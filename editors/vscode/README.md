# Rob for VS Code

Colors for `.rob` files, and for the ` ```rob ` blocks in Markdown. It also closes brackets and
quotes, and comments lines with the shortcut of the editor. It does not show errors yet: use
`rob check`.

It is not on the marketplace yet. To install it from this folder:

```sh
npx @vscode/vsce package --skip-license
code --install-extension rob-0.1.0.vsix
```

The colors come from `syntaxes/rob.tmLanguage.json`, a TextMate grammar that other editors can read
too.
