// Panel de Audio WiFi Cast. Sin dependencias: HTML + JS. Habla con el backend Rust por
// window.__TAURI__.core.invoke (o con una maqueta si la pagina se abre con ?mock=1).
(() => {
  'use strict';

  const params = new URLSearchParams(location.search);
  const invoke = params.has('mock') ? mockBackend() : window.__TAURI__.core.invoke;

  const $ = (s) => document.querySelector(s);
  const el = (tag, cls, html) => { const e = document.createElement(tag); if (cls) e.className = cls; if (html != null) e.innerHTML = html; return e; };
  const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const clamp = (v, a, b) => Math.max(a, Math.min(b, v));

  let state = null;
  let structKey = '';
  let drag = null;               // arrastre en curso
  const pairText = {};           // codigo escrito por celular (sobrevive a los redibujos)
  const pairError = {};
  const pairBusy = {};
  const sliderActive = new Set();

  // identidad de cada app: inicial + tinte palido de su propio tono (no es dato, es identidad)
  const hueOf = (name) => { let h = 0; for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0; return (h * 47) % 360; };
  const initial = (name) => (name.match(/[A-Za-z0-9]/) || ['?'])[0].toUpperCase();
  function avatar(name) {
    const h = hueOf(name);
    return `<div class="avatar" style="background:hsl(${h} 32% 22%);color:hsl(${h} 70% 82%)">${esc(initial(name))}</div>`;
  }

  const MIC_ICON = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/></svg>';
  const kindOf = (name) => { const a = state && state.apps.find((x) => x.name === name); return a ? a.kind : 'app'; };
  // entradas: "Headset Microphone (Placa de audio)" -> nombre corto + equipo
  const splitName = (name) => { const i = name.indexOf(' ('); return i > 0 ? [name.slice(0, i), name.slice(i + 2, -1)] : [name, '']; };
  const shortName = (name) => kindOf(name) === 'input' ? splitName(name)[0] : name;
  function srcAvatar(name) { return kindOf(name) === 'input' ? '<div class="avatar mic">' + MIC_ICON + '</div>' : avatar(name); }

  function toast(msg, ms = 2600) {
    const t = $('#toast'); t.textContent = msg; t.hidden = false;
    clearTimeout(toast._t); toast._t = setTimeout(() => (t.hidden = true), ms);
  }

  // ---------- medidor de nivel segmentado ----------
  const SEG = 24;
  const vuHTML = () => '<div class="vu" aria-hidden="true">' + '<i></i>'.repeat(SEG) + '</div>';
  function setVu(vu, level) {
    const db = 20 * Math.log10(Math.max(level, 1e-4));
    const frac = clamp((db + 54) / 54, 0, 1);
    const on = Math.round(frac * SEG);
    const segs = vu.children;
    for (let i = 0; i < segs.length; i++) {
      const lit = i < on;
      segs[i].classList.toggle('on', lit);
      segs[i].classList.toggle('hot', lit && i >= SEG - 3);
    }
  }

  // ---------- estado ----------
  async function refresh() {
    try { state = await invoke('get_state'); } catch (e) { console.error(e); return; }
    render();
  }

  function structureOf(s) {
    return JSON.stringify([
      s.devices.map((d) => [d.id, d.name, d.state, d.link, d.ip]),
      s.routes.map((r) => [r.source, r.device, r.capture]),
      s.apps.map((a) => [a.name, a.present, a.active]),
      s.discovery_error || '',
    ]);
  }

  const devName = (id) => (state.devices.find((d) => d.id === id) || { name: id }).name;

  // solo se manda audio a un celular emparejado cuya direccion paso la verificacion
  const canSend = (d) => d.state === 'paired' && d.link === 'verified';
  const linkText = (d) => d.link === 'verifying' ? 'Verificando' : 'No verificado';

  function statusOf(d) {
    switch (d.state) {
      case 'paired': return canSend(d) ? ['online', 'En línea · emparejado'] : ['warn', 'Emparejado · ' + linkText(d).toLowerCase()];
      case 'unpaired': return ['warn', 'Sin emparejar'];
      case 'offline': return ['', 'Sin conexión'];
      case 'nokey': return ['warn', 'Falta la clave de esta PC'];
      case 'other': return ['', 'Emparejado con otra PC'];
      default: return ['', d.state];
    }
  }

  // la frase bajo el titulo: lo primero que hay que saber
  function findingOf(s) {
    const offline = s.routes.filter((r) => { const d = s.devices.find((x) => x.id === r.device); return d && d.state !== 'paired'; });
    if (offline.length) { const names = [...new Set(offline.map((r) => devName(r.device)))]; return `${names.join(' y ')} sin conexión: ${offline.length === 1 ? 'su ruta espera' : 'sus rutas esperan'} a que vuelva.`; }
    const closed = s.routes.filter((r) => { const a = s.apps.find((x) => x.name.toLowerCase() === r.source.toLowerCase()); return !a || !a.present; });
    if (closed.length) { const c = closed[0].source; return kindOf(c) === 'input' ? `${shortName(c)} está desconectada: su ruta suena cuando vuelva.` : `${c} no está abierta: su ruta suena cuando vuelva a reproducir.`; }
    const unchecked = s.routes.map((r) => s.devices.find((x) => x.id === r.device)).find((d) => d && d.state === 'paired' && !canSend(d));
    if (unchecked) return unchecked.link === 'verifying' ? `Verificando ${unchecked.name}…` : `${unchecked.name} no verificado: no se le manda audio. Revisá que su app esté actualizada.`;
    const failed = s.routes.find((r) => r.capture === 'failed');
    if (failed) return `No se pudo capturar ${shortName(failed.source)}: se reintenta solo.`;
    const live = s.routes.filter((r) => r.live);
    if (!live.length && s.routes.length) return 'Preparando el envío…';
    if (live.length) {
      const r = live[0]; const more = live.length - 1;
      return `${shortName(r.source)} suena en ${devName(r.device)}${more ? ` y en ${more} ruta${more > 1 ? 's' : ''} más` : ''}.`;
    }
    const unp = s.devices.filter((d) => d.state === 'unpaired');
    if (unp.length) return `${unp[0].name} espera el código para emparejarse.`;
    if (!s.devices.length) return 'Todavía no hay celulares a la vista.';
    return 'Nada se está mandando: arrastrá una app o una entrada a un celular.';
  }

  // ---------- dibujo ----------
  function render() {
    const s = state;
    $('#pcname').textContent = s.pc.name;
    $('#finding').textContent = findingOf(s);
    const banner = $('#banner');
    const avisos = [s.discovery_error, s.store_warning].filter(Boolean).join(' · ');
    banner.hidden = !avisos;
    banner.textContent = avisos;
    $('#empty').hidden = s.devices.length > 0;

    const key = structureOf(s);
    const typing = document.activeElement && document.activeElement.classList.contains('code-input');
    if (key !== structKey && !drag && !typing && sliderActive.size === 0) {
      structKey = key;
      renderSources();
      renderDevices();
    }
    renderKpis();
    renderTable();
    updateLive();
  }

  function renderKpis() {
    const s = state;
    const paired = s.devices.filter(canSend).length;
    const total = s.devices.length;
    const sounding = s.apps.filter((a) => a.present && a.active).length;
    const cuts = s.routes.reduce((n, r) => n + (r.underruns || 0), 0);
    const cells = [
      ['Celulares en línea', `${paired}<span class="unit">de ${total}</span>`, 'emparejados y verificados ahora'],
      ['Rutas activas', `${s.routes.filter((r) => r.live).length}<span class="unit">de ${s.routes.length}</span>`, 'app → celular, mandando audio'],
      ['Fuentes sonando', `${sounding}`, 'apps y entradas con señal ahora'],
      ['Cortes de audio', `${cuts}`, 'desde que arrancó cada ruta'],
    ];
    const host = $('#kpis');
    const html = cells.map(([l, v, c]) => `<div class="kpi"><div class="label">${esc(l)}</div><div class="value">${v}</div><div class="cap">${esc(c)}</div></div>`).join('');
    if (host._html !== html) { host.innerHTML = html; host._html = html; }
  }

  // tabla "Estado de las rutas": lo que hace cada ruta ahora mismo
  function renderTable() {
    const s = state;
    const host = $("#routes-table");
    let html;
    if (!s.routes.length) {
      html = '<div class="empty-slot"><p>Todavía no hay rutas.</p><p class="small">Arrastrá una app a la columna de un celular emparejado.</p></div>';
    } else {
      const rows = s.routes.map((r) => {
        const d = s.devices.find((x) => x.id === r.device) || { name: r.device, state: "offline" };
        const a = s.apps.find((x) => x.name.toLowerCase() === r.source.toLowerCase());
        let pill = '<span class="pill ok">Mandando</span>';
        if (d.state !== "paired") pill = '<span class="pill warn">Esperando al celular</span>';
        else if (!canSend(d)) pill = '<span class="pill warn">' + linkText(d) + '</span>';
        else if (!a || !a.present) pill = '<span class="pill warn">' + (kindOf(r.source) === 'input' ? 'Entrada desconectada' : 'App cerrada') + '</span>';
        else if (r.capture === 'failed') pill = '<span class="pill bad">Falló la captura</span>';
        else if (!r.live) pill = '<span class="pill">Iniciando</span>';
        else if (r.capture === 'partial') pill = '<span class="pill warn">Mandando en parte</span>';
        else if (!a.active) pill = '<span class="pill">En silencio</span>';
        return `<tr><td><div class="ident">${srcAvatar(r.source)}<span>${esc(shortName(r.source))}</span></div></td>
          <td class="muted">${esc(d.name)}</td><td class="num">${Math.round(r.gain * 100)}%</td><td>${pill}</td>
          <td class="num">${r.live ? (r.underruns || 0) : '<span class="dash">–</span>'}</td></tr>`;
      }).join("");
      html = `<table class="routes"><thead><tr><th>Fuente</th><th>Celular</th><th class="num">Volumen</th><th>Estado</th><th class="num">Cortes</th></tr></thead><tbody>${rows}</tbody></table>`;
    }
    if (host._html !== html) { host.innerHTML = html; host._html = html; }
  }

  function sourceRow(a) {
    const c = el('div', 'src' + (a.active && a.present ? ' live' : '') + (a.present ? '' : ' absent'));
    c.dataset.source = a.name;
    let title = a.name, sub = a.present ? (a.active ? 'Sonando' : 'Sin sonido ahora') : 'No está abierta';
    if (a.kind === 'input') {
      const [n, hw] = splitName(a.name);
      title = n; sub = [hw, a.default ? 'Predeterminada' : ''].filter(Boolean).join(' · ') || 'Entrada';
      c.title = a.name;
    }
    c.innerHTML = `${srcAvatar(a.name)}<div class="body"><div class="name">${esc(title)}</div>
      <div class="sub">${esc(sub)}</div>${vuHTML()}</div>`;
    c.addEventListener('pointerdown', (e) => startDrag(e, a.name, null, c));
    return c;
  }

  function renderSources() {
    const list = $('#source-list');
    list.innerHTML = '';
    const ord = (a, b) => (b.present - a.present) || (b.active - a.active) || a.name.localeCompare(b.name);
    const apps = state.apps.filter((a) => a.kind !== 'input').sort(ord);
    if (apps.length === 0) list.append(el('p', 'side-hint', 'Ninguna app está reproduciendo audio. Poné música o un video y aparece acá.'));
    for (const a of apps) list.append(sourceRow(a));
    const ilist = $('#input-list');
    ilist.innerHTML = '';
    const ins = state.apps.filter((a) => a.kind === 'input').sort((a, b) => (b.default ? 1 : 0) - (a.default ? 1 : 0) || a.name.localeCompare(b.name));
    if (ins.length === 0) ilist.append(el('p', 'side-hint', 'No hay micrófonos ni entradas de línea conectadas.'));
    for (const a of ins) ilist.append(sourceRow(a));
  }

  function makeSlider(valuePct, onInput, key) {
    const s = el('div', 'slider');
    s.tabIndex = 0; s.setAttribute('role', 'slider'); s.setAttribute('aria-label', 'Volumen');
    s.setAttribute('aria-valuemin', '0'); s.setAttribute('aria-valuemax', '150');
    s.innerHTML = '<div class="track"><div class="fill"></div></div><div class="tick"></div><div class="thumb"></div>';
    const fill = s.querySelector('.fill'), thumb = s.querySelector('.thumb');
    const set = (v) => {
      v = clamp(Math.round(v), 0, 150);
      const p = (v / 150) * 100;
      fill.style.width = p + '%'; thumb.style.left = p + '%';
      s.setAttribute('aria-valuenow', String(v)); s.setAttribute('aria-valuetext', v + '%');
      s._v = v; return v;
    };
    s.setValue = set; set(valuePct);
    const fromEvent = (e) => { const r = s.getBoundingClientRect(); return ((e.clientX - r.left) / r.width) * 150; };
    s.addEventListener('pointerdown', (e) => {
      e.stopPropagation(); s.setPointerCapture(e.pointerId); sliderActive.add(key);
      let v = set(fromEvent(e)); if (Math.abs(v - 100) <= 3) v = set(100); onInput(v);
      const move = (ev) => { let w = set(fromEvent(ev)); if (Math.abs(w - 100) <= 3) w = set(100); onInput(w); };
      const up = () => { s.removeEventListener('pointermove', move); s.removeEventListener('pointerup', up); s.removeEventListener('pointercancel', up); sliderActive.delete(key); };
      s.addEventListener('pointermove', move); s.addEventListener('pointerup', up); s.addEventListener('pointercancel', up);
    });
    s.addEventListener('keydown', (e) => {
      const step = e.shiftKey ? 10 : 5;
      if (e.key === 'ArrowRight' || e.key === 'ArrowUp') { e.preventDefault(); onInput(set(s._v + step)); }
      if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') { e.preventDefault(); onInput(set(s._v - step)); }
    });
    return s;
  }

  const X_ICON = '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/></svg>';

  function routeCard(r, d) {
    const app = state.apps.find((a) => a.name.toLowerCase() === r.source.toLowerCase()) || { name: r.source, active: false, present: false };
    const failed = r.capture === 'failed';
    const waiting = !(canSend(d) && app.present) || failed;
    const c = el('div', 'route' + (waiting ? ' waiting' : ''));
    c.dataset.source = r.source; c.dataset.device = r.device;
    const isIn = kindOf(r.source) === 'input';
    const sub = d.state !== 'paired' ? 'Esperando al celular' : !canSend(d) ? linkText(d) : (!app.present ? (isIn ? 'Entrada desconectada' : 'La app no está abierta') : failed ? 'Falló la captura, reintentando' : (app.active ? (isIn ? 'Con señal' : 'Sonando') : (isIn ? 'Sin señal ahora' : 'Sin sonido ahora')));
    const pct = Math.round(r.gain * 100);
    c.innerHTML = `<div class="route-top">${srcAvatar(r.source)}
        <div class="body"><div class="name" title="${esc(r.source)}">${esc(shortName(r.source))}</div><div class="sub">${esc(sub)}</div></div>
        <button class="xbtn" title="Quitar de este celular" aria-label="Quitar ${esc(shortName(r.source))} de ${esc(d.name)}">${X_ICON}</button></div>
      ${vuHTML()}<div class="vol"><span class="pct">${pct}%</span></div>`;
    const key = r.source + '|' + r.device;
    let t = 0;
    const slider = makeSlider(pct, (v) => {
      c.querySelector('.pct').textContent = v + '%';
      clearTimeout(t); t = setTimeout(() => invoke('set_route', { source: r.source, device: r.device, gain: v / 100 }), 40);
    }, key);
    const vol = c.querySelector('.vol'); vol.insertBefore(slider, vol.firstChild);
    c.querySelector('.xbtn').addEventListener('click', async (e) => {
      e.stopPropagation();
      await invoke('remove_route', { source: r.source, device: r.device }); structKey = ''; refresh();
    });
    c.addEventListener('pointerdown', (e) => {
      if (e.target.closest('.slider,.xbtn')) return;
      startDrag(e, r.source, r.device, c);
    });
    return c;
  }

  function pairBox(d) {
    const box = el('div', 'pairbox');
    box.innerHTML = `<p>Mirá el <b>código de 6 dígitos</b> en la pantalla del celular y escribilo acá.</p>`;
    const inp = el('input', 'code-input');
    inp.inputMode = 'numeric'; inp.maxLength = 6; inp.placeholder = '000000'; inp.autocomplete = 'off';
    inp.setAttribute('aria-label', 'Código de emparejamiento');
    inp.value = pairText[d.id] || '';
    const err = el('div', 'err', esc(pairError[d.id] || ''));
    const btn = el('button', 'btn primary', pairBusy[d.id] ? 'Emparejando…' : 'Emparejar');
    const go = async () => {
      const code = inp.value.replace(/\D/g, '');
      if (code.length !== 6) { pairError[d.id] = 'El código tiene 6 dígitos.'; err.textContent = pairError[d.id]; return; }
      pairBusy[d.id] = true; btn.disabled = true; btn.textContent = 'Emparejando…'; err.textContent = '';
      try {
        const msg = await invoke('pair_device', { id: d.id, code });
        pairError[d.id] = ''; pairText[d.id] = ''; toast(msg);
      } catch (e) { pairError[d.id] = String(e); }
      pairBusy[d.id] = false;
      // con Enter el foco queda en el campo y el panel no redibuja mientras se escribe: se suelta
      // el foco y se restaura el boton a mano, asi nunca queda en "Emparejando..."
      if (document.activeElement === inp) inp.blur();
      btn.disabled = false; btn.textContent = 'Emparejar'; err.textContent = pairError[d.id] || '';
      structKey = ''; refresh();
    };
    inp.addEventListener('input', () => { inp.value = inp.value.replace(/\D/g, '').slice(0, 6); pairText[d.id] = inp.value; });
    inp.addEventListener('keydown', (e) => { if (e.key === 'Enter') go(); });
    btn.addEventListener('click', go);
    box.append(inp, err, btn);
    return box;
  }

  function renderDevices() {
    const host = $('#devices');
    host.innerHTML = '';
    for (const d of state.devices) {
      const [dotCls, label] = statusOf(d);
      const col = el('div', 'column');
      col.dataset.device = d.id;
      const head = el('div', 'col-head');
      head.innerHTML = `<div class="col-id"><div class="col-title"><span class="dot ${dotCls}"></span><span class="t">${esc(d.name)}</span></div>
        <div class="col-sub">${esc(label)}${d.ip ? ' · ' + esc(d.ip) : ''}</div></div>`;
      if (d.state === 'paired' || d.state === 'offline' || d.state === 'nokey') {
        const b = el('button', 'btn link', 'Olvidar');
        b.title = 'Olvidar este celular';
        b.addEventListener('click', async () => {
          if (!confirm(`¿Olvidar "${d.name}"? Se borran su emparejamiento y sus rutas.`)) return;
          try {
            const aviso = await invoke('forget_device', { id: d.id });
            if (aviso) toast(aviso, 8000);
          } catch (e) { toast(String(e)); }
          structKey = ''; refresh();
        });
        head.append(b);
      }
      col.append(head);

      const canRoute = d.state === 'paired' || d.state === 'offline';
      if (d.state === 'unpaired' || d.state === 'nokey') {
        col.append(pairBox(d));
      } else {
        const zone = el('div', 'zone' + (canRoute ? '' : ' blocked'));
        zone.dataset.zone = d.id;
        const routes = state.routes.filter((r) => r.device === d.id);
        if (routes.length === 0) zone.append(el('div', 'slot', canRoute ? 'Soltá una app o una entrada acá para que este celular la escuche.' : 'Este celular no puede recibir audio ahora.'));
        for (const r of routes) zone.append(routeCard(r, d));
        if (routes.length && canRoute) zone.append(el("div", "slot", "Soltá otra fuente acá."));
        col.append(zone);
      }

      host.append(col);
    }
  }

  function updateLive() {
    for (const c of document.querySelectorAll('.src')) {
      const a = state.apps.find((x) => x.name === c.dataset.source); if (!a) continue;
      setVu(c.querySelector('.vu'), a.present && a.active ? a.peak : 0);
    }
    for (const c of document.querySelectorAll('.route')) {
      const r = state.routes.find((x) => x.source === c.dataset.source && x.device === c.dataset.device); if (!r) continue;
      setVu(c.querySelector('.vu'), r.live ? r.level * r.gain : 0);
      const sl = c.querySelector('.slider');
      if (!sliderActive.has(r.source + '|' + r.device) && document.activeElement !== sl) {
        const p = Math.round(r.gain * 100);
        if (sl._v !== p) { sl.setValue(p); c.querySelector('.pct').textContent = p + '%'; }
      }
    }
  }

  // ---------- arrastrar y soltar (eventos de puntero: sirve con mouse y tactil) ----------
  function startDrag(e, source, fromDevice, node) {
    if (e.button !== undefined && e.button !== 0) return;
    drag = { source, fromDevice, node, sx: e.clientX, sy: e.clientY, active: false, ghost: null, over: null };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp, { once: true });
    window.addEventListener('pointercancel', onCancel, { once: true });
  }

  function onMove(e) {
    if (!drag) return;
    if (!drag.active) {
      if (Math.hypot(e.clientX - drag.sx, e.clientY - drag.sy) < 5) return;
      drag.active = true;
      const app = state.apps.find((a) => a.name === drag.source) || { name: drag.source, active: true, present: true };
      drag.ghost = el('div', 'ghost', `${srcAvatar(drag.source)}<div><div class="name">${esc(shortName(drag.source))}</div><div class="sub">${app.active ? 'Sonando' : 'Sin sonido ahora'}</div></div>`);
      document.body.append(drag.ghost);
      drag.node.classList.add('dragging-src');
      document.body.style.cursor = 'grabbing';
    }
    drag.ghost.style.left = (e.clientX - 40) + 'px';
    drag.ghost.style.top = (e.clientY - 24) + 'px';
    const target = document.elementFromPoint(e.clientX, e.clientY);
    const zone = target && (target.closest('.zone') || (target.closest('.column') && target.closest('.column').querySelector('.zone')));
    for (const z of document.querySelectorAll('.zone.over')) if (z !== zone) z.classList.remove('over');
    $('.side').classList.remove('drop-remove');
    if (zone) { zone.classList.add('over'); drag.over = { zone: zone.dataset.zone }; }
    else if (drag.fromDevice && target && target.closest('.side')) { $('.side').classList.add('drop-remove'); drag.over = { remove: true }; }
    else drag.over = null;
  }

  function endDrag() {
    window.removeEventListener('pointermove', onMove);
    if (drag && drag.ghost) drag.ghost.remove();
    if (drag) drag.node.classList.remove('dragging-src');
    for (const z of document.querySelectorAll('.zone.over')) z.classList.remove('over');
    $('.side').classList.remove('drop-remove');
    document.body.style.cursor = '';
  }

  async function onUp() {
    const d = drag; endDrag(); drag = null;
    if (!d || !d.active || !d.over) return;
    try {
      if (d.over.remove) {
        await invoke('remove_route', { source: d.source, device: d.fromDevice });
      } else if (d.over.zone) {
        const dev = state.devices.find((x) => x.id === d.over.zone);
        if (!dev || (dev.state !== 'paired' && dev.state !== 'offline')) { toast('Primero emparejá ese celular.'); return; }
        if (d.fromDevice === d.over.zone) return;
        const existing = state.routes.find((r) => r.source === d.source && r.device === d.over.zone);
        const gain = d.fromDevice ? ((state.routes.find((r) => r.source === d.source && r.device === d.fromDevice) || {}).gain ?? 1) : 1;
        await invoke('set_route', { source: d.source, device: d.over.zone, gain: existing ? existing.gain : gain });
        if (d.fromDevice) await invoke('remove_route', { source: d.source, device: d.fromDevice });
      }
    } catch (e) { toast(String(e)); }
    structKey = ''; refresh();
  }
  function onCancel() { endDrag(); drag = null; }

  // ---------- maqueta para revisar el diseno en un navegador (?mock=1) ----------
  function mockBackend() {
    const m = {
      pc: { id: 'mock', name: 'PC-ESTUDIO' },
      apps: [
        { name: 'Reproductor', pid: 1, active: true, peak: 0.4, present: true },
        { name: 'chrome', pid: 2, active: true, peak: 0.15, present: true },
        { name: 'Discord', pid: 3, active: false, peak: 0, present: true },
        { name: 'OBS', pid: 4, active: false, peak: 0, present: false },
        { name: 'Headset Microphone (Placa de audio)', kind: 'input', default: true, pid: 0, active: true, peak: 0.2, present: true },
        { name: 'Micrófono (Dispositivo virtual)', kind: 'input', default: false, pid: 0, active: false, peak: 0, present: true },
      ],
      devices: [
        { id: 'a1', name: 'Celular de prueba', ip: '192.168.1.10', online: true, state: 'paired', link: 'verified' },
        { id: 'b2', name: 'Tablet de prueba', ip: '192.168.1.11', online: true, state: 'unpaired' },
        { id: 'c3', name: 'Tablet del estudio', ip: '192.168.1.12', online: false, state: 'offline' },
      ],
      routes: [{ source: 'Reproductor', device: 'a1', gain: 1, live: true, capture: 'ok', underruns: 0, level: 0.4 },
        { source: 'Headset Microphone (Placa de audio)', device: 'a1', gain: 0.8, live: true, capture: 'ok', underruns: 0, level: 0.2 }],
    };
    const wave = (t, k) => Math.abs(Math.sin(t / 380 + k)) * Math.abs(Math.sin(t / 1100 + k * 2));
    return async (cmd, args = {}) => {
      if (cmd === 'get_state') {
        const t = Date.now();
        m.apps.forEach((a, i) => { if (a.active) a.peak = wave(t, i) * 0.7 + 0.02; });
        m.routes.forEach((r) => { const a = m.apps.find((x) => x.name === r.source); r.level = a ? a.peak : 0; });
        return JSON.parse(JSON.stringify(m));
      }
      if (cmd === 'set_route') {
        const r = m.routes.find((x) => x.source === args.source && x.device === args.device);
        if (r) r.gain = args.gain; else m.routes.push({ source: args.source, device: args.device, gain: args.gain, live: true, capture: 'ok', underruns: 0, level: 0 });
      }
      if (cmd === 'remove_route') m.routes = m.routes.filter((x) => !(x.source === args.source && x.device === args.device));
      if (cmd === 'pair_device') {
        if (args.code !== '123456') throw 'código incorrecto';
        Object.assign(m.devices.find((d) => d.id === args.id), { state: 'paired', link: 'verified' }); return 'Emparejado con ' + m.devices.find((d) => d.id === args.id).name;
      }
      if (cmd === 'forget_device') { m.devices = m.devices.filter((d) => d.id !== args.id); m.routes = m.routes.filter((r) => r.device !== args.id); }
      return null;
    };
  }

  refresh();
  setInterval(refresh, 500);
})();
