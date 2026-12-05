// Cliente minimo del protocolo de depuracion de WebView2 (CDP) para probar el panel real.
// Uso: node cdp.js eval "<js>"        -> evalua JS en la pagina (await permitido) e imprime el resultado
//      node cdp.js shot <archivo.png> -> captura de pantalla de la pagina
// Requiere el panel abierto con WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222
const fs = require('fs');
const PORT = process.env.CDP_PORT || 9222;

async function main() {
  const [cmd, arg] = process.argv.slice(2);
  const pages = await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();
  const page = pages.find((p) => p.type === 'page' && !p.url.startsWith('devtools')) || pages[0];
  if (!page) throw new Error('no hay paginas');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0;
  const pending = new Map();
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pending.has(d.id)) { pending.get(d.id)(d); pending.delete(d.id); } };
  const send = (method, params = {}) => new Promise((res) => { const i = ++id; pending.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });

  if (cmd === 'eval') {
    // se envuelve en una funcion async para permitir 'await' al nivel superior
    const r = await send('Runtime.evaluate', { expression: `(async()=>(${arg}))()`, awaitPromise: true, returnByValue: true });
    console.log(r.result.exceptionDetails ? 'ERROR: ' + JSON.stringify(r.result.exceptionDetails) : (typeof r.result.result.value === 'string' ? r.result.result.value : JSON.stringify(r.result.result.value)));
  } else if (cmd === 'shot') {
    const r = await send('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(arg, Buffer.from(r.result.data, 'base64'));
    console.log('guardado ' + arg);
  } else {
    console.log('uso: node cdp.js eval "<js>" | shot <archivo.png>');
  }
  ws.close();
}
main().catch((e) => { console.error('fallo:', e.message); process.exit(1); });
