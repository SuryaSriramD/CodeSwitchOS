// MIT licensed compatibility fixture. Uses a deliberately bounded VS Code API subset.
const vscode = require('vscode');
exports.activate = function (context) {
  const diagnostics = vscode.languages.createDiagnosticCollection('codeswitch-demo');
  function inspect(document) {
    if (document.languageId !== 'codeswitch-demo') return;
    const index = document.getText().indexOf('ERROR');
    const entries = index < 0 ? [] : [new vscode.Diagnostic(new vscode.Range(document.positionAt(index), document.positionAt(index + 5)), 'Replace ERROR with a valid value.', vscode.DiagnosticSeverity.Error)];
    diagnostics.set(document.uri, entries);
  }
  context.subscriptions.push(diagnostics, vscode.workspace.onDidOpenTextDocument(inspect), vscode.workspace.onDidChangeTextDocument(event => inspect(event.document)));
  context.subscriptions.push(vscode.languages.registerCompletionItemProvider('codeswitch-demo', { provideCompletionItems() {
    const item = new vscode.CompletionItem('hello', vscode.CompletionItemKind.Keyword);
    item.insertText = 'hello world'; item.detail = 'From the isolated CodeSwitchOS demo extension'; return [item];
  }}));
  vscode.workspace.textDocuments.forEach(inspect);
};
