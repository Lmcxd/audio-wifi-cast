// Vista previa del icono adaptable de Android (misma geometria que ic_launcher_foreground.xml)
// con mascara circular, de cuadrado redondeado y la zona segura (66 de 108 dp).
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const out = path.join(__dirname, 'out');
const bars = `<g transform="translate(54 54) scale(2.6) translate(-12 -13)" fill="#C6F24E">
  <path d="M4,12 h2 a1,1 0 0 1 1,1 v7 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-7 a1,1 0 0 1 1,-1 z"/>
  <path d="M11,5 h2 a1,1 0 0 1 1,1 v14 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-14 a1,1 0 0 1 1,-1 z"/>
  <path d="M18,9 h2 a1,1 0 0 1 1,1 v10 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-10 a1,1 0 0 1 1,-1 z"/></g>`;
const icon = (clip, extra = '') => `<svg viewBox="0 0 108 108" width="216" height="216"><defs><clipPath id="c${clip.id}">${clip.shape}</clipPath></defs>
  <g clip-path="url(#c${clip.id})"><rect width="108" height="108" fill="#0C0D0F"/>${bars}</g>${extra}</svg>`;
const circle = { id: 1, shape: '<circle cx="54" cy="54" r="36"/>' };
const squircle = { id: 2, shape: '<rect x="18" y="18" width="72" height="72" rx="20"/>' };
const full = `<svg viewBox="0 0 108 108" width="216" height="216"><rect width="108" height="108" fill="#0C0D0F"/>${bars}
  <rect x="21" y="21" width="66" height="66" fill="none" stroke="#888" stroke-dasharray="2 2" stroke-width=".6"/>
  <circle cx="54" cy="54" r="36" fill="none" stroke="#e5484d" stroke-width=".6"/></svg>`;
const mono = `<svg viewBox="0 0 108 108" width="216" height="216"><defs><clipPath id="c3"><circle cx="54" cy="54" r="36"/></clipPath></defs>
  <g clip-path="url(#c3)"><rect width="108" height="108" fill="#d8d8d8"/><g transform="translate(54 54) scale(2.6) translate(-12 -13)" fill="#2b2b2b">
  <path d="M4,12 h2 a1,1 0 0 1 1,1 v7 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-7 a1,1 0 0 1 1,-1 z"/>
  <path d="M11,5 h2 a1,1 0 0 1 1,1 v14 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-14 a1,1 0 0 1 1,-1 z"/>
  <path d="M18,9 h2 a1,1 0 0 1 1,1 v10 a1,1 0 0 1 -1,1 h-2 a1,1 0 0 1 -1,-1 v-10 a1,1 0 0 1 1,-1 z"/></g></g></svg>`;
const cap = (t) => `<div style="color:#b4b4b4;font:13px sans-serif;text-align:center;margin-top:6px">${t}</div>`;
const html = `<body style="margin:0;background:#33363c;display:flex;gap:30px;padding:28px;align-items:flex-start">
  <div>${icon(circle)}${cap('Circulo')}</div><div>${icon(squircle)}${cap('Cuadrado redondeado')}</div>
  <div>${full}${cap('Capa completa (gris: zona segura, rojo: circulo)')}</div><div>${mono}${cap('Tema monocromo (Android 13+)')}</div></body>`;
fs.writeFileSync(path.join(out, 'android-preview.html'), html);
execFileSync('C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe', ['--headless=new', '--disable-gpu', '--window-size=1060,340',
  '--force-device-scale-factor=1', '--screenshot=' + path.join(out, 'android-preview.png'), 'file:///' + path.join(out, 'android-preview.html').replace(/\\/g, '/')], { stdio: 'ignore' });
console.log('ok');
