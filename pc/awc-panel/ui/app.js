// Audio WiFi Cast panel. No dependencies: HTML + JS. Talks to the Rust backend through
// window.__TAURI__.core.invoke (or a mock backend if the page is opened with ?mock=1).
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
  let drag = null;               // drag in progress
  const pairText = {};           // code typed per phone (survives redraws)
  const pairError = {};
  const pairBusy = {};
  const sliderActive = new Set();

  // identity of each app: initial + pale tint of its own hue (not data, just identity)
  const hueOf = (name) => { let h = 0; for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0; return (h * 47) % 360; };
  const initial = (name) => (name.match(/[A-Za-z0-9]/) || ['?'])[0].toUpperCase();
  function avatar(name) {
    const h = hueOf(name);
    return `<div class="avatar" style="background:hsl(${h} 32% 22%);color:hsl(${h} 70% 82%)">${esc(initial(name))}</div>`;
  }

  const MIC_ICON = '<svg viewBox="0 0 24 24" width="17" height="17" aria-hidden="true"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/></svg>';
  const kindOf = (name) => { const a = state && state.apps.find((x) => x.name === name); return a ? a.kind : 'app'; };
  // inputs: "Headset Microphone (Sound card)" -> short name + device
  const splitName = (name) => { const i = name.indexOf(' ('); return i > 0 ? [name.slice(0, i), name.slice(i + 2, -1)] : [name, '']; };
  const shortName = (name) => kindOf(name) === 'input' ? splitName(name)[0] : name;
  function srcAvatar(name) { return kindOf(name) === 'input' ? '<div class="avatar mic">' + MIC_ICON + '</div>' : avatar(name); }

  function toast(msg, ms = 2600) {
    const t = $('#toast'); t.textContent = msg; t.hidden = false;
    clearTimeout(toast._t); toast._t = setTimeout(() => (t.hidden = true), ms);
  }

  // ---------- segmented level meter ----------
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

  // ---------- state ----------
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

  // audio is only sent to a paired phone whose address passed verification
  const canSend = (d) => d.state === 'paired' && d.link === 'verified';
  const linkText = (d) => d.link === 'verifying' ? 'Verifying' : 'Not verified';

  function statusOf(d) {
    switch (d.state) {
      case 'paired': return canSend(d) ? ['online', 'Online · paired'] : ['warn', 'Paired · ' + linkText(d).toLowerCase()];
      case 'unpaired': return ['warn', 'Not paired'];
      case 'offline': return ['', 'Offline'];
      case 'nokey': return ['warn', 'Key missing on this PC'];
      case 'other': return ['', 'Paired with another PC'];
      default: return ['', d.state];
    }
  }

  // the sentence under the title: the first thing to know
  function findingOf(s) {
    const offline = s.routes.filter((r) => { const d = s.devices.find((x) => x.id === r.device); return d && d.state !== 'paired'; });
    if (offline.length) { const names = [...new Set(offline.map((r) => devName(r.device)))]; return `${names.join(' and ')} offline: ${offline.length === 1 ? 'its route is waiting' : 'their routes are waiting'} for it to return.`; }
    const closed = s.routes.filter((r) => { const a = s.apps.find((x) => x.name.toLowerCase() === r.source.toLowerCase()); return !a || !a.present; });
    if (closed.length) { const c = closed[0].source; return kindOf(c) === 'input' ? `${shortName(c)} is disconnected: its route will play when it returns.` : `${c} is not open: its route will play when it starts playing again.`; }
    const unchecked = s.routes.map((r) => s.devices.find((x) => x.id === r.device)).find((d) => d && d.state === 'paired' && !canSend(d));
    if (unchecked) return unchecked.link === 'verifying' ? `Verifying ${unchecked.name}…` : `${unchecked.name} not verified: no audio is sent to it. Check that its app is up to date.`;
    const failed = s.routes.find((r) => r.capture === 'failed');
    if (failed) return `Could not capture ${shortName(failed.source)}: retrying automatically.`;
    const live = s.routes.filter((r) => r.live);
    if (!live.length && s.routes.length) return 'Preparing to send…';
    if (live.length) {
      const r = live[0]; const more = live.length - 1;
      return `${shortName(r.source)} is playing on ${devName(r.device)}${more ? ` and ${more} more route${more > 1 ? 's' : ''}` : ''}.`;
    }
    const unp = s.devices.filter((d) => d.state === 'unpaired');
    if (unp.length) return `${unp[0].name} is waiting for the code to pair.`;
    if (!s.devices.length) return 'No phones in sight yet.';
    return 'Nothing is being sent: drag an app or an input to a phone.';
  }

  // ---------- drawing ----------
  function render() {
    const s = state;
    $('#pcname').textContent = s.pc.name;
    $('#finding').textContent = findingOf(s);
    const banner = $('#banner');
    const warnings = [s.discovery_error, s.store_warning].filter(Boolean).join(' · ');
    banner.hidden = !warnings;
    banner.textContent = warnings;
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
      ['Phones online', `${paired}<span class="unit">of ${total}</span>`, 'paired and verified now'],
      ['Active routes', `${s.routes.filter((r) => r.live).length}<span class="unit">of ${s.routes.length}</span>`, 'app → phone, sending audio'],
      ['Sources playing', `${sounding}`, 'apps and inputs with signal now'],
      ['Audio dropouts', `${cuts}`, 'since each route started'],
    ];
    const host = $('#kpis');
    const html = cells.map(([l, v, c]) => `<div class="kpi"><div class="label">${esc(l)}</div><div class="value">${v}</div><div class="cap">${esc(c)}</div></div>`).join('');
    if (host._html !== html) { host.innerHTML = html; host._html = html; }
  }

  // "Route status" table: what each route is doing right now
  function renderTable() {
    const s = state;
    const host = $("#routes-table");
    let html;
    if (!s.routes.length) {
      html = '<div class="empty-slot"><p>No routes yet.</p><p class="small">Drag an app to the column of a paired phone.</p></div>';
    } else {
      const rows = s.routes.map((r) => {
        const d = s.devices.find((x) => x.id === r.device) || { name: r.device, state: "offline" };
        const a = s.apps.find((x) => x.name.toLowerCase() === r.source.toLowerCase());
        let pill = '<span class="pill ok">Sending</span>';
        if (d.state !== "paired") pill = '<span class="pill warn">Waiting for the phone</span>';
        else if (!canSend(d)) pill = '<span class="pill warn">' + linkText(d) + '</span>';
        else if (!a || !a.present) pill = '<span class="pill warn">' + (kindOf(r.source) === 'input' ? 'Input disconnected' : 'App closed') + '</span>';
        else if (r.capture === 'failed') pill = '<span class="pill bad">Capture failed</span>';
        else if (!r.live) pill = '<span class="pill">Starting</span>';
        else if (r.capture === 'partial') pill = '<span class="pill warn">Partially sending</span>';
        else if (!a.active) pill = '<span class="pill">Silent</span>';
        return `<tr><td><div class="ident">${srcAvatar(r.source)}<span>${esc(shortName(r.source))}</span></div></td>
          <td class="muted">${esc(d.name)}</td><td class="num">${Math.round(r.gain * 100)}%</td><td>${pill}</td>
          <td class="num">${r.live ? (r.underruns || 0) : '<span class="dash">–</span>'}</td></tr>`;
      }).join("");
      html = `<table class="routes"><thead><tr><th>Source</th><th>Phone</th><th class="num">Volume</th><th>Status</th><th class="num">Dropouts</th></tr></thead><tbody>${rows}</tbody></table>`;
    }
    if (host._html !== html) { host.innerHTML = html; host._html = html; }
  }

  function sourceRow(a) {
    const c = el('div', 'src' + (a.active && a.present ? ' live' : '') + (a.present ? '' : ' absent'));
    c.dataset.source = a.name;
    let title = a.name, sub = a.present ? (a.active ? 'Playing' : 'No sound now') : 'Not open';
    if (a.kind === 'input') {
      const [n, hw] = splitName(a.name);
      title = n; sub = [hw, a.default ? 'Default' : ''].filter(Boolean).join(' · ') || 'Input';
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
    if (apps.length === 0) list.append(el('p', 'side-hint', 'No app is playing audio. Play some music or a video and it will show up here.'));
    for (const a of apps) list.append(sourceRow(a));
    const ilist = $('#input-list');
    ilist.innerHTML = '';
    const ins = state.apps.filter((a) => a.kind === 'input').sort((a, b) => (b.default ? 1 : 0) - (a.default ? 1 : 0) || a.name.localeCompare(b.name));
    if (ins.length === 0) ilist.append(el('p', 'side-hint', 'No microphones or line inputs connected.'));
    for (const a of ins) ilist.append(sourceRow(a));
  }

  function makeSlider(valuePct, onInput, key) {
    const s = el('div', 'slider');
    s.tabIndex = 0; s.setAttribute('role', 'slider'); s.setAttribute('aria-label', 'Volume');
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
    const sub = d.state !== 'paired' ? 'Waiting for the phone' : !canSend(d) ? linkText(d) : (!app.present ? (isIn ? 'Input disconnected' : 'The app is not open') : failed ? 'Capture failed, retrying' : (app.active ? (isIn ? 'Has signal' : 'Playing') : (isIn ? 'No signal now' : 'No sound now')));
    const pct = Math.round(r.gain * 100);
    c.innerHTML = `<div class="route-top">${srcAvatar(r.source)}
        <div class="body"><div class="name" title="${esc(r.source)}">${esc(shortName(r.source))}</div><div class="sub">${esc(sub)}</div></div>
        <button class="xbtn" title="Remove from this phone" aria-label="Remove ${esc(shortName(r.source))} from ${esc(d.name)}">${X_ICON}</button></div>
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
    box.innerHTML = `<p>Look at the <b>6-digit code</b> on the phone screen and type it here.</p>`;
    const inp = el('input', 'code-input');
    inp.inputMode = 'numeric'; inp.maxLength = 6; inp.placeholder = '000000'; inp.autocomplete = 'off';
    inp.setAttribute('aria-label', 'Pairing code');
    inp.value = pairText[d.id] || '';
    const err = el('div', 'err', esc(pairError[d.id] || ''));
    const btn = el('button', 'btn primary', pairBusy[d.id] ? 'Pairing…' : 'Pair');
    const go = async () => {
      const code = inp.value.replace(/\D/g, '');
      if (code.length !== 6) { pairError[d.id] = 'The code has 6 digits.'; err.textContent = pairError[d.id]; return; }
      pairBusy[d.id] = true; btn.disabled = true; btn.textContent = 'Pairing…'; err.textContent = '';
      try {
        const msg = await invoke('pair_device', { id: d.id, code });
        pairError[d.id] = ''; pairText[d.id] = ''; toast(msg);
      } catch (e) { pairError[d.id] = String(e); }
      pairBusy[d.id] = false;
      // with Enter the focus stays in the field and the panel does not redraw while typing: focus is
      // released and the button is restored by hand, so it never stays on "Pairing..."
      if (document.activeElement === inp) inp.blur();
      btn.disabled = false; btn.textContent = 'Pair'; err.textContent = pairError[d.id] || '';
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
        const b = el('button', 'btn link', 'Forget');
        b.title = 'Forget this phone';
        b.addEventListener('click', async () => {
          if (!confirm(`Forget "${d.name}"? Its pairing and routes will be deleted.`)) return;
          try {
            const warning = await invoke('forget_device', { id: d.id });
            if (warning) toast(warning, 8000);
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
        if (routes.length === 0) zone.append(el('div', 'slot', canRoute ? 'Drop an app or an input here to have this phone play it.' : 'This phone cannot receive audio now.'));
        for (const r of routes) zone.append(routeCard(r, d));
        if (routes.length && canRoute) zone.append(el("div", "slot", "Drop another source here."));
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

  // ---------- drag and drop (pointer events: works with mouse and touch) ----------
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
      drag.ghost = el('div', 'ghost', `${srcAvatar(drag.source)}<div><div class="name">${esc(shortName(drag.source))}</div><div class="sub">${app.active ? 'Playing' : 'No sound now'}</div></div>`);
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
        if (!dev || (dev.state !== 'paired' && dev.state !== 'offline')) { toast('Pair that phone first.'); return; }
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

  // ---------- mock to review the design in a browser (?mock=1) ----------
  function mockBackend() {
    const m = {
      pc: { id: 'mock', name: 'PC-STUDIO' },
      apps: [
        { name: 'Player', pid: 1, active: true, peak: 0.4, present: true },
        { name: 'chrome', pid: 2, active: true, peak: 0.15, present: true },
        { name: 'Discord', pid: 3, active: false, peak: 0, present: true },
        { name: 'OBS', pid: 4, active: false, peak: 0, present: false },
        { name: 'Headset Microphone (Sound card)', kind: 'input', default: true, pid: 0, active: true, peak: 0.2, present: true },
        { name: 'Microphone (Virtual device)', kind: 'input', default: false, pid: 0, active: false, peak: 0, present: true },
      ],
      devices: [
        { id: 'a1', name: 'Test phone', ip: '192.168.1.10', online: true, state: 'paired', link: 'verified' },
        { id: 'b2', name: 'Test tablet', ip: '192.168.1.11', online: true, state: 'unpaired' },
        { id: 'c3', name: 'Studio tablet', ip: '192.168.1.12', online: false, state: 'offline' },
      ],
      routes: [{ source: 'Player', device: 'a1', gain: 1, live: true, capture: 'ok', underruns: 0, level: 0.4 },
        { source: 'Headset Microphone (Sound card)', device: 'a1', gain: 0.8, live: true, capture: 'ok', underruns: 0, level: 0.2 }],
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
        if (args.code !== '123456') throw 'incorrect code';
        Object.assign(m.devices.find((d) => d.id === args.id), { state: 'paired', link: 'verified' }); return 'Paired with ' + m.devices.find((d) => d.id === args.id).name;
      }
      if (cmd === 'forget_device') { m.devices = m.devices.filter((d) => d.id !== args.id); m.routes = m.routes.filter((r) => r.device !== args.id); }
      return null;
    };
  }

  refresh();
  setInterval(refresh, 500);
})();
