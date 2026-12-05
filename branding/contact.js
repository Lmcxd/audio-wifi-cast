// Hoja de contacto: los tamaños chicos del icono ampliados x3 para revisarlos a ojo.
const fs = require('fs');
const { execFileSync } = require('child_process');
const path = require('path');
const out = path.join(__dirname, 'out');
const sizes = [16, 24, 32, 48, 64, 128];
const html = '<body style="margin:0;background:#202328;display:flex;gap:28px;align-items:flex-end;padding:24px">' +
  sizes.map((s) => `<div style="text-align:center;color:#b4b4b4;font:13px sans-serif"><img src="icon-${s}.png" style="width:${s * 3}px;image-rendering:pixelated"><br>${s} px</div>`).join('') + '</body>';
fs.writeFileSync(path.join(out, 'contact.html'), html);
execFileSync('C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
  ['--headless=new', '--disable-gpu', '--window-size=1000,520', '--force-device-scale-factor=1',
   '--screenshot=' + path.join(out, 'contact.png'), 'file:///' + path.join(out, 'contact.html').replace(/\\/g, '/')], { stdio: 'ignore' });
console.log('ok');
