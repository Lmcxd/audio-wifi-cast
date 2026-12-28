// Minimal client for the WebView2 debugging protocol (CDP), for testing the real panel.
// Usage: node cdp.js eval "<js>"       -> evaluates JS in the page (await allowed) and prints the result
//        node cdp.js shot <file.png>    -> screenshot of the page
// Requires the panel to be open with WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222
const fs = require('fs');
const PORT = process.env.CDP_PORT || 9222;

async function main() {
  const [cmd, arg] = process.argv.slice(2);
  const pages = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
  const page = pages.find((p) => p.type === 'page' && !p.url.startsWith('devtools')) || pages[0];
  if (!page) throw new Error('no pages');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0;
  const pending = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } };
  const send = (method, params = {}) => new Promise((res) => { const i = ++id; pending.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });

  if (cmd === 'eval') {
    // wrapped in an async function to allow top-level await
    const r = await send('Runtime.evaluate', { expression: `(async()=>(${arg}))()`, awaitPromise: true, returnByValue: true });
    console.log(r.result.exceptionDetails ? 'ERROR: ' + JSON.stringify(r.result.exceptionDetails) : (typeof r.result.result.value === 'string' ? r.result.result.value : JSON.stringify(r.result.result.value)));
  } else if (cmd === 'shot') {
    const r = await send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(arg, Buffer.from(r.result.data, 'base64'));
    console.log('saved ' + arg);
  } else {
    console.log('usage: node cdp.js eval "<js>" | shot <file.png>');
  }
  ws.close();
}
main().catch((e) => { console.error('failed:', e.message); process.exit(1); });
