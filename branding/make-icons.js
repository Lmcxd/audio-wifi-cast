// Genera los iconos de la PC a partir de icon.svg usando Edge headless (sin descargar nada).
// Uso: node make-icons.js   -> escribe en pc/awc-panel/src-tauri/icons y en branding/out
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const EDGE = 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe';
const here = __dirname;
const out = path.join(here, 'out');
const icons = path.join(here, '..', 'pc', 'awc-panel', 'src-tauri', 'icons');
fs.mkdirSync(out, { recursive: true });
const svg = fs.readFileSync(path.join(here, 'icon.svg'), 'utf8');

function render(size) {
  const html = path.join(out, `r${size}.html`);
  const png = path.join(out, `icon-${size}.png`);
  fs.writeFileSync(html, `<!doctype html><html><body style="margin:0;background:transparent"><div style="width:${size}px;height:${size}px">${svg.replace('width="1024" height="1024"', `width="${size}" height="${size}"`)}</div></body></html>`);
  execFileSync(EDGE, ['--headless=new', '--disable-gpu', '--hide-scrollbars', '--force-device-scale-factor=1',
    '--default-background-color=00000000', `--window-size=${size},${size}`, `--screenshot=${png}`, 'file:///' + html.replace(/\\/g, '/')], { stdio: 'ignore' });
  fs.unlinkSync(html);
  return png;
}

const sizes = [16, 24, 32, 48, 64, 128, 256, 512];
const pngs = {};
for (const s of sizes) { pngs[s] = render(s); console.log('png', s, fs.statSync(pngs[s]).size, 'bytes'); }

// ICO con entradas PNG (Windows Vista o mas nuevo)
function makeIco(list) {
  const imgs = list.map((s) => fs.readFileSync(pngs[s]));
  const head = Buffer.alloc(6); head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(list.length, 4);
  const dir = Buffer.alloc(16 * list.length);
  let offset = 6 + dir.length;
  list.forEach((s, i) => {
    const b = i * 16;
    dir.writeUInt8(s >= 256 ? 0 : s, b); dir.writeUInt8(s >= 256 ? 0 : s, b + 1);
    dir.writeUInt8(0, b + 2); dir.writeUInt8(0, b + 3);
    dir.writeUInt16LE(1, b + 4); dir.writeUInt16LE(32, b + 6);
    dir.writeUInt32LE(imgs[i].length, b + 8); dir.writeUInt32LE(offset, b + 12);
    offset += imgs[i].length;
  });
  return Buffer.concat([head, dir, ...imgs]);
}
fs.writeFileSync(path.join(out, 'icon.ico'), makeIco([16, 24, 32, 48, 64, 128, 256]));

// copiar a la carpeta de iconos de Tauri (se reemplaza su contenido)
for (const f of fs.readdirSync(icons)) fs.rmSync(path.join(icons, f), { recursive: true, force: true });
fs.copyFileSync(path.join(out, 'icon.ico'), path.join(icons, 'icon.ico'));
fs.copyFileSync(pngs[32], path.join(icons, '32x32.png'));
fs.copyFileSync(pngs[64], path.join(icons, '64x64.png'));
fs.copyFileSync(pngs[128], path.join(icons, '128x128.png'));
fs.copyFileSync(pngs[256], path.join(icons, '128x128@2x.png'));
fs.copyFileSync(pngs[512], path.join(icons, 'icon.png'));
console.log('iconos escritos en', icons);
