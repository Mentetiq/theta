/* Theta built-in browser panel + full PTY terminal panel (multi-tab, persistent shell). */
(function () {
  'use strict';
  if (window.__thetaPanelsLoaded) return;
  window.__thetaPanelsLoaded = true;

  var browserPanel = null;
  var terminalPanel = null;
  var browserOpen = false;
  var terminalOpen = false;
  var lastBrowserUrl = '';
  var boundsQueued = false;
  var ptySessions = [];
  var activePtyId = null;
  var ptyCounter = 0;
  var ptyListening = false;
  var xtermThemeObserver = null;

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }

  function svgIcon(kind) {
    var paths = {
      browser: '<circle cx="12" cy="12" r="9"></circle><path d="M3 12h18"></path><path d="M12 3c2.6 2.6 4 5.6 4 9s-1.4 6.4-4 9c-2.6-2.6-4-5.6-4-9s1.4-6.4 4-9z"></path>',
      terminal: '<rect x="3" y="4" width="18" height="16" rx="2"></rect><path d="m7 9 3 3-3 3"></path><path d="M13 15h4"></path>',
      back: '<path d="m15 18-6-6 6-6"></path>',
      forward: '<path d="m9 18 6-6-6-6"></path>',
      reload: '<path d="M20 12a8 8 0 1 1-2.3-5.7"></path><path d="M20 4v5h-5"></path>',
      close: '<path d="M18 6 6 18"></path><path d="m6 6 12 12"></path>',
      plus: '<path d="M12 5v14"></path><path d="M5 12h14"></path>',
      lock: '<rect x="5" y="11" width="14" height="9" rx="2"></rect><path d="M8 11V8a4 4 0 0 1 8 0v3"></path>',
    };
    return '<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + (paths[kind] || '') + '</svg>';
  }

  function tr(s) {
    try { return window.__thetaT ? window.__thetaT(s) : s; } catch (e) { return s; }
  }

  function setSideVars() {
    var tb = document.querySelector('.titlebar');
    var h = tb ? Math.round(tb.getBoundingClientRect().height) : 46;
    document.documentElement.style.setProperty('--theta-titlebar-h', (h || 46) + 'px');
    var w = Math.max(380, Math.min(620, Math.round(window.innerWidth * 0.44)));
    document.documentElement.style.setProperty('--theta-side-w', w + 'px');
  }

  function syncSideTabs() {
    var active = browserOpen ? 'browser' : terminalOpen ? 'terminal' : '';
    var tabs = document.querySelectorAll('.theta-side-tab');
    for (var i = 0; i < tabs.length; i++) {
      var own = tabs[i].getAttribute('data-side-tab');
      tabs[i].classList.toggle('active', own === active);
    }
  }

  function updateSideLayout() {
    setSideVars();
    document.body.classList.toggle('theta-side-open', browserOpen || terminalOpen);
    syncSideTabs();
  }

  function addStyles() {
    if (document.getElementById('theta-panels-style')) return;
    var st = document.createElement('style');
    st.id = 'theta-panels-style';
    st.textContent = [
      ':root{--theta-side-w:520px}',
      'body.theta-side-open .workspace-main{margin-right:var(--theta-side-w)}',
      '.theta-side-pane{position:fixed;top:var(--theta-titlebar-h,46px);right:0;bottom:0;width:var(--theta-side-w);z-index:9000;display:none;flex-direction:column;border-left:1px solid var(--border);background:var(--bg);overflow:hidden}',
      '.theta-side-pane.open{display:flex}',
      '.theta-side-tabs{flex:0 0 40px;height:40px;display:flex;align-items:center;gap:2px;padding:0 8px;border-bottom:1px solid var(--border);background:var(--bg-elev)}',
      '.theta-side-tab{height:28px;padding:0 9px;display:inline-flex;align-items:center;gap:6px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--text-3);font-size:12px;font-family:var(--font-ui);cursor:pointer;white-space:nowrap}',
      '.theta-side-tab:hover{background:var(--surface-2);color:var(--text-2)}',
      '.theta-side-tab.active{background:var(--surface);border-color:var(--border);color:var(--text)}',
      '.theta-side-tabs-grow{flex:1}',
      '.theta-pane-close{width:26px;height:26px;display:grid;place-items:center;border-radius:6px;border:none;background:transparent;color:var(--text-3);cursor:pointer;font-size:17px;line-height:1}',
      '.theta-pane-close:hover{background:var(--surface-2);color:var(--text)}',
      '.theta-browser-bar{display:flex;align-items:center;gap:6px;padding:7px 8px;border-bottom:1px solid var(--border);background:var(--bg);flex:0 0 auto}',
      '.theta-browser-nav{display:flex;align-items:center;gap:2px}',
      '.theta-browser-btn{width:28px;height:28px;display:grid;place-items:center;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--text-2);cursor:pointer}',
      '.theta-browser-btn:hover{background:var(--surface-2);color:var(--text)}',
      '.theta-browser-addr{flex:1;min-width:0;height:30px;border-radius:7px;border:1px solid var(--border);background:var(--surface);color:var(--text);padding:0 9px;font-family:var(--font-mono);font-size:11.6px;outline:none}',
      '.theta-browser-addr:focus{border-color:var(--border-strong)}',
      '.theta-browser-view{flex:1;min-height:0;position:relative;background:var(--surface);color:var(--text-3);display:flex;align-items:center;justify-content:center;text-align:center}',
      '.theta-browser-placeholder{display:flex;flex-direction:column;align-items:center;gap:6px;padding:20px;max-width:270px}',
      '.theta-browser-placeholder strong{font-size:13px;color:var(--text-2);font-weight:600}',
      '.theta-browser-placeholder span{font-size:12px;line-height:1.45}',
      '.theta-browser-status{flex:0 0 auto;height:26px;display:flex;align-items:center;padding:0 10px;border-top:1px solid var(--border);background:var(--bg-elev);color:var(--text-3);font-size:10.8px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}',
      '.theta-term-bar{flex:0 0 38px;display:flex;align-items:center;gap:4px;padding:4px 8px;border-bottom:1px solid var(--border);background:var(--bg)}',
      '.theta-term-tabs{display:flex;align-items:center;gap:4px;flex:1;min-width:0;overflow-x:auto}',
      '.theta-term-tab{display:inline-flex;align-items:center;gap:6px;height:28px;padding:0 8px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--text-3);font-size:11.6px;cursor:pointer;white-space:nowrap}',
      '.theta-term-tab:hover{background:var(--surface-2);color:var(--text-2)}',
      '.theta-term-tab.active{background:var(--surface);border-color:var(--border);color:var(--text)}',
      '.theta-term-tab.dead{opacity:.65}',
      '.theta-term-tab-x{display:inline-grid;place-items:center;width:16px;height:16px;border-radius:4px;font-size:12px;line-height:1;color:var(--text-3)}',
      '.theta-term-tab-x:hover{background:var(--surface-3);color:var(--text)}',
      '.theta-term-add{height:28px;min-width:28px;padding:0 7px;display:inline-flex;align-items:center;justify-content:center;gap:4px;border-radius:7px;border:1px solid transparent;background:transparent;color:var(--text-2);cursor:pointer;font-size:11.5px}',
      '.theta-term-add:hover{background:var(--surface-2);color:var(--text)}',
      '.theta-term-hosts{flex:1;min-height:0;position:relative;background:var(--bg)}',
      '.theta-term-host{position:absolute;inset:0;padding:6px 4px 4px 8px;display:none}',
      '.theta-term-host.active{display:block}',
      '@media (max-width:860px){:root{--theta-side-w:min(420px,70vw)}}',
    ].join('\n');
    document.head.appendChild(st);
  }

  // ---------------- Browser panel ----------------

  function buildBrowserPanel() {
    if (browserPanel) return browserPanel;
    var p = el('div', 'theta-browser-panel theta-side-pane theta-panel');
    p.setAttribute('data-testid', 'browser-panel');
    p.innerHTML =
      '<div class="theta-side-tabs">' +
      '<button type="button" class="theta-side-tab" data-side-tab="browser">' + svgIcon('browser') + '<span>Браузер</span></button>' +
      '<button type="button" class="theta-side-tab" data-side-tab="terminal">' + svgIcon('terminal') + '<span>Терминал</span></button>' +
      '<span class="theta-side-tabs-grow"></span>' +
      '<button type="button" class="theta-pane-close" data-b="close" title="Закрыть панель">×</button>' +
      '</div>' +
      '<div class="theta-browser-bar">' +
      '<div class="theta-browser-nav">' +
      '<button type="button" class="theta-browser-btn" data-b="back" title="Назад">' + svgIcon('back') + '</button>' +
      '<button type="button" class="theta-browser-btn" data-b="forward" title="Вперёд">' + svgIcon('forward') + '</button>' +
      '<button type="button" class="theta-browser-btn" data-b="reload" title="Обновить">' + svgIcon('reload') + '</button>' +
      '</div>' +
      '<input class="theta-browser-addr" data-testid="browser-address" spellcheck="false" autocomplete="off" placeholder="http://localhost:5173" aria-label="Адрес" />' +
      '<button type="button" class="btn btn-secondary btn-sm" data-b="go">Перейти</button>' +
      '</div>' +
      '<div class="theta-browser-view" data-testid="browser-view"><div class="theta-browser-placeholder"><strong>Введите адрес страницы</strong><span>Локальный сервер или сайт откроется здесь.</span></div></div>' +
      '<div class="theta-browser-status">Готово</div>';
    (document.querySelector('.app') || document.body).appendChild(p);
    var addr = p.querySelector('.theta-browser-addr');
    var status = p.querySelector('.theta-browser-status');
    function navigate() {
      var value = addr.value.trim();
      if (!value) return;
      lastBrowserUrl = value;
      status.textContent = tr('Загрузка…') + ' ' + value;
      if (window.theta && window.theta.browser) {
        sendBrowserBounds(function () {
          window.theta.browser.navigate(value).then(applyBrowserState).catch(function (err) {
            status.textContent = String((err && err.message) || err);
          });
        });
      }
    }
    p.querySelector('[data-b="go"]').addEventListener('click', navigate);
    addr.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); navigate(); }
      if (e.key === 'Escape') { e.preventDefault(); hideBrowser(); }
    });
    p.addEventListener('click', function (e) {
      var tab = e.target && e.target.closest ? e.target.closest('[data-side-tab]') : null;
      if (tab) {
        if (tab.getAttribute('data-side-tab') === 'terminal') showTerminalPanel();
        return;
      }
      var btn = e.target && e.target.closest ? e.target.closest('[data-b]') : null;
      if (!btn) return;
      var action = btn.getAttribute('data-b');
      if (!window.theta || !window.theta.browser) return;
      if (action === 'back') window.theta.browser.back().then(applyBrowserState).catch(function () {});
      else if (action === 'forward') window.theta.browser.forward().then(applyBrowserState).catch(function () {});
      else if (action === 'reload') window.theta.browser.reload().then(applyBrowserState).catch(function () {});
      else if (action === 'close') hideBrowser();
    });
    return p;
  }

  function applyBrowserState(st) {
    if (!st) return;
    var p = browserPanel;
    if (!p) return;
    var addr = p.querySelector('.theta-browser-addr');
    var status = p.querySelector('.theta-browser-status');
    if (st.url && document.activeElement !== addr) addr.value = st.url;
    if (st.url) lastBrowserUrl = st.url;
    var parts = [];
    if (st.title) parts.push(st.title);
    if (st.url) parts.push(st.url);
    if (parts.length) status.textContent = parts.join(' · ');
    else if (!status.textContent || status.textContent === tr('Готово')) status.textContent = tr('Готово');
  }

  function sendBrowserBounds(done) {
    boundsQueued = false;
    if (!browserPanel) { if (done) done(); return; }
    var view = browserPanel.querySelector('.theta-browser-view');
    if (!view) { if (done) done(); return; }
    var rect = view.getBoundingClientRect();
    var bounds = {
      x: Math.round(rect.left),
      y: Math.round(rect.top),
      width: Math.round(rect.width),
      height: Math.round(rect.height),
      visible: browserOpen,
    };
    if (window.theta && window.theta.browser) {
      window.theta.browser.setBounds(bounds).then(function () { if (done) done(); }).catch(function () { if (done) done(); });
    } else if (done) done();
  }

  function queueBrowserBounds() {
    if (boundsQueued) return;
    boundsQueued = true;
    requestAnimationFrame(function () { sendBrowserBounds(); });
  }

  function showBrowser(url, skipNavigate) {
    addStyles();
    if (terminalOpen) hideTerminalPanel();
    var p = buildBrowserPanel();
    browserPanel = p;
    browserOpen = true;
    p.classList.add('open');
    updateSideLayout();
    var addr = p.querySelector('.theta-browser-addr');
    if (url) {
      addr.value = url;
      lastBrowserUrl = url;
      if (!skipNavigate && window.theta && window.theta.browser) {
        sendBrowserBounds(function () {
          window.theta.browser.navigate(url).then(applyBrowserState).catch(function () {});
        });
      }
    } else if (lastBrowserUrl && !addr.value) {
      addr.value = lastBrowserUrl;
    }
    requestAnimationFrame(function () {
      queueBrowserBounds();
      if (!window.theta || !window.theta.browser || !addr.value) addr.focus();
      else addr.select();
    });
    window.setTimeout(queueBrowserBounds, 120);
  }

  function hideBrowser() {
    if (!browserPanel) return;
    browserOpen = false;
    browserPanel.classList.remove('open');
    updateSideLayout();
    if (window.theta && window.theta.browser) {
      window.theta.browser.close().then(applyBrowserState).catch(function () {});
    }
  }

  // ---------------- Terminal panel (real PTY + xterm.js) ----------------

  function uiColors() {
    var app = document.querySelector('.app') || document.body;
    var cs = getComputedStyle(app);
    var g = function (name, fb) { var v = cs.getPropertyValue(name).trim(); return v || fb; };
    return {
      bg: g('--bg', '#ffffff'),
      elev: g('--bg-elev', '#f7f7f8'),
      text: g('--text', '#111111'),
      text2: g('--text-2', '#555555'),
      border: g('--border', '#dddddd'),
      accent: g('--text', '#111111'),
    };
  }

  function xtermTheme() {
    var c = uiColors();
    return {
      background: c.bg,
      foreground: c.text,
      cursor: c.text,
      cursorAccent: c.bg,
      selectionBackground: 'rgba(128,128,128,0.32)',
      black: c.text,
      brightBlack: c.text2,
      white: c.bg,
      brightWhite: c.text,
      blue: '#3b82f6',
      brightBlue: '#60a5fa',
      green: '#16a34a',
      brightGreen: '#22c55e',
      yellow: '#d97706',
      brightYellow: '#f59e0b',
      red: '#dc2626',
      brightRed: '#ef4444',
      magenta: '#9333ea',
      brightMagenta: '#c084fc',
      cyan: '#0891b2',
      brightCyan: '#22d3ee',
    };
  }

  function updateXtermThemes() {
    var theme = xtermTheme();
    for (var i = 0; i < ptySessions.length; i++) {
      try { ptySessions[i].term.options.theme = theme; } catch (e) {}
    }
  }

  function buildTerminalPanel() {
    if (terminalPanel) return terminalPanel;
    var p = el('div', 'theta-term-panel theta-side-pane theta-panel');
    p.setAttribute('data-testid', 'pty-panel');
    p.innerHTML =
      '<div class="theta-side-tabs">' +
      '<button type="button" class="theta-side-tab" data-side-tab="browser">' + svgIcon('browser') + '<span>Браузер</span></button>' +
      '<button type="button" class="theta-side-tab" data-side-tab="terminal">' + svgIcon('terminal') + '<span>Терминал</span></button>' +
      '<span class="theta-side-tabs-grow"></span>' +
      '<button type="button" class="theta-pane-close" data-testid="pty-close" title="Скрыть терминал">×</button>' +
      '</div>' +
      '<div class="theta-term-bar">' +
      '<div class="theta-term-tabs" data-testid="pty-tabs"></div>' +
      '<button type="button" class="theta-term-add" data-testid="pty-new-tab" title="Новая вкладка">' + svgIcon('plus') + '</button>' +
      '</div>' +
      '<div class="theta-term-hosts" data-testid="pty-hosts"></div>';
    (document.querySelector('.app') || document.body).appendChild(p);
    p.querySelector('[data-testid="pty-new-tab"]').addEventListener('click', function () { createPtySession(); });
    p.querySelector('[data-testid="pty-close"]').addEventListener('click', function () { hideTerminalPanel(); });
    p.addEventListener('click', function (e) {
      var tab = e.target && e.target.closest ? e.target.closest('[data-side-tab]') : null;
      if (!tab) return;
      if (tab.getAttribute('data-side-tab') === 'browser') showBrowser(lastBrowserUrl || '');
    });
    if (window.ResizeObserver) {
      var ro = new ResizeObserver(function () {
        if (terminalOpen) fitActiveTerminal();
      });
      ro.observe(p.querySelector('.theta-term-hosts'));
    }
    return p;
  }

  function ensurePtyEvents() {
    if (ptyListening) return;
    ptyListening = true;
    try {
      if (window.__TAURI__ && window.__TAURI__.event) {
        window.__TAURI__.event.listen('theta:pty', function (e) {
          var msg = e.payload || {};
          var sess = null;
          for (var i = 0; i < ptySessions.length; i++) if (ptySessions[i].id === msg.id) sess = ptySessions[i];
          if (!sess) return;
          if (msg.type === 'data' && msg.data) {
            try {
              var bin = atob(msg.data);
              var bytes = new Uint8Array(bin.length);
              for (var j = 0; j < bin.length; j++) bytes[j] = bin.charCodeAt(j);
              sess.term.write(bytes);
            } catch (err) {}
          } else if (msg.type === 'exit') {
            sess.dead = true;
            sess.exited = true;
            try { sess.term.write('\r\n\x1b[90m[process exited' + (typeof msg.code === 'number' ? ' with code ' + msg.code : '') + ']\x1b[0m\r\n'); } catch (err) {}
            renderTabs();
          }
        });
      }
    } catch (err) {}
  }

  function renderTabs() {
    if (!terminalPanel) return;
    var tabs = terminalPanel.querySelector('[data-testid="pty-tabs"]');
    tabs.innerHTML = '';
    ptySessions.forEach(function (s) {
      var tab = el('button', 'theta-term-tab' + (s.id === activePtyId ? ' active' : '') + (s.dead ? ' dead' : ''));
      tab.type = 'button';
      tab.setAttribute('data-pty-tab', s.id);
      tab.textContent = s.title;
      var x = el('span', 'theta-term-tab-x', '×');
      x.title = 'Close tab';
      x.addEventListener('click', function (ev) {
        ev.stopPropagation();
        closePtySession(s.id);
      });
      tab.appendChild(x);
      tab.addEventListener('click', function () { activatePtySession(s.id); });
      tabs.appendChild(tab);
    });
  }

  function activatePtySession(id) {
    activePtyId = id;
    ptySessions.forEach(function (s) {
      s.host.classList.toggle('active', s.id === id);
    });
    renderTabs();
    var active = ptySessions.filter(function (s) { return s.id === id; })[0];
    if (active) {
      requestAnimationFrame(function () {
        try { active.fit.fit(); active.term.focus(); } catch (e) {}
        if (window.theta && window.theta.pty) window.theta.pty.resize(active.id, active.term.cols, active.term.rows).catch(function () {});
      });
    }
  }

  function fitActiveTerminal() {
    var active = ptySessions.filter(function (s) { return s.id === activePtyId; })[0];
    if (!active) return;
    try {
      active.fit.fit();
      if (window.theta && window.theta.pty) window.theta.pty.resize(active.id, active.term.cols, active.term.rows).catch(function () {});
    } catch (e) {}
  }

  function createPtySession() {
    if (!window.Terminal || !window.FitAddon) {
      ptySessions.push({
        id: 'missing', title: tr('Терминал недоступен'), dead: true,
        term: { write: function () {} }, fit: { fit: function () {} },
        host: el('div'), dispose: function () {},
      });
      return;
    }
    addStyles();
    ensurePtyEvents();
    var p = buildTerminalPanel();
    ptyCounter += 1;
    var id = 'pty-' + Date.now().toString(36) + '-' + ptyCounter;
    var host = el('div', 'theta-term-host');
    p.querySelector('[data-testid="pty-hosts"]').appendChild(host);
    var term = new window.Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: 'JetBrains Mono, Consolas, Cascadia Code, monospace',
      scrollback: 5000,
      allowProposedApi: true,
      convertEol: false,
      theme: xtermTheme(),
    });
    var fit = new window.FitAddon.FitAddon();
    term.loadAddon(fit);
    term.open(host);
    var sess = { id: id, title: tr('Терминал') + ' ' + ptyCounter, term: term, fit: fit, host: host, dead: false, exited: false };
    ptySessions.push(sess);
    activePtyId = id;
    host.classList.add('active');
    renderTabs();
    try { fit.fit(); } catch (e) {}
    term.onData(function (data) {
      if (window.theta && window.theta.pty) window.theta.pty.write(id, data).catch(function () {});
    });
    term.onResize(function (size) {
      if (window.theta && window.theta.pty) window.theta.pty.resize(id, size.cols, size.rows).catch(function () {});
    });
    if (window.theta && window.theta.pty) {
      window.theta.pty.create({ id: id, cols: term.cols || 100, rows: term.rows || 30, cwd: '' }).then(function () {
        try { fit.fit(); } catch (e) {}
        window.theta.pty.resize(id, term.cols, term.rows).catch(function () {});
        term.focus();
      }).catch(function (err) {
        term.write('\r\n\x1b[31m' + String((err && err.message) || err) + '\x1b[0m\r\n');
      });
    } else {
      term.write('\r\n\x1b[31mTerminal backend is not available in this build.\x1b[0m\r\n');
    }
    return sess;
  }

  function closePtySession(id) {
    var idx = -1;
    for (var i = 0; i < ptySessions.length; i++) if (ptySessions[i].id === id) idx = i;
    if (idx < 0) return;
    var sess = ptySessions[idx];
    ptySessions.splice(idx, 1);
    if (window.theta && window.theta.pty) window.theta.pty.kill(id).catch(function () {});
    try { sess.term.dispose(); } catch (e) {}
    try { sess.host.remove(); } catch (e) {}
    if (activePtyId === id) {
      var next = ptySessions[ptySessions.length - 1];
      activePtyId = next ? next.id : null;
      if (next) activatePtySession(next.id);
    }
    renderTabs();
    if (!ptySessions.length) {
      var hosts = terminalPanel ? terminalPanel.querySelector('[data-testid="pty-hosts"]') : null;
      if (hosts && terminalOpen) createPtySession();
    }
  }

  function showTerminalPanel() {
    addStyles();
    if (browserOpen) hideBrowser();
    var p = buildTerminalPanel();
    terminalPanel = p;
    terminalOpen = true;
    p.classList.add('open');
    updateSideLayout();
    if (!ptySessions.length) createPtySession();
    else activatePtySession(activePtyId || ptySessions[0].id);
    if (!xtermThemeObserver) {
      try {
        xtermThemeObserver = new MutationObserver(updateXtermThemes);
        var app = document.querySelector('.app');
        if (app) xtermThemeObserver.observe(app, { attributes: true, attributeFilter: ['data-theme', 'data-color-theme'] });
      } catch (e) {}
    }
    requestAnimationFrame(function () { if (terminalOpen) fitActiveTerminal(); });
  }

  function hideTerminalPanel() {
    terminalOpen = false;
    if (terminalPanel) terminalPanel.classList.remove('open');
    updateSideLayout();
  }

  // ---------------- Titlebar buttons & shortcuts ----------------

  function injectTitlebarButtons() {
    var right = document.querySelector('.titlebar-right');
    if (!right) return;
    var toggle = right.querySelector('[data-testid="workbench-toggle"]');
    if (!toggle) return;
    if (!right.querySelector('[data-testid="browser-toggle"]')) {
      var b = el('button', 'titlebar-icon-btn');
      b.type = 'button';
      b.setAttribute('data-testid', 'browser-toggle');
      b.title = 'Браузер (Ctrl+Alt+B)';
      b.setAttribute('aria-label', 'Браузер');
      b.innerHTML = svgIcon('browser');
      b.addEventListener('click', function () { if (browserOpen) hideBrowser(); else showBrowser(); });
      toggle.parentNode.insertBefore(b, toggle);
    }
    if (!right.querySelector('[data-testid="terminal-toggle"]')) {
      var t = el('button', 'titlebar-icon-btn');
      t.type = 'button';
      t.setAttribute('data-testid', 'terminal-toggle');
      t.title = 'Терминал (Ctrl+Alt+T)';
      t.setAttribute('aria-label', 'Терминал');
      t.innerHTML = svgIcon('terminal');
      t.addEventListener('click', function () { if (terminalOpen) hideTerminalPanel(); else showTerminalPanel(); });
      toggle.parentNode.insertBefore(t, toggle);
    }
  }

  function onKeyDown(e) {
    if (e.ctrlKey && !e.altKey && !e.metaKey && (e.key === '`' || e.code === 'Backquote')) {
      e.preventDefault();
      if (terminalOpen) hideTerminalPanel(); else showTerminalPanel();
      return;
    }
    if (e.ctrlKey && e.altKey && !e.shiftKey && (e.code === 'KeyB' || e.key === 'b' || e.key === 'B')) {
      e.preventDefault();
      if (browserOpen) hideBrowser(); else showBrowser(lastBrowserUrl || '');
      return;
    }
    if (e.ctrlKey && e.altKey && !e.shiftKey && (e.code === 'KeyT' || e.key === 't' || e.key === 'T')) {
      e.preventDefault();
      if (terminalOpen) hideTerminalPanel(); else showTerminalPanel();
      return;
    }
    if (e.ctrlKey && e.shiftKey && !e.altKey && (e.key === 'E' || e.key === 'e')) {
      e.preventDefault();
      if (browserOpen) hideBrowser(); else showBrowser(lastBrowserUrl || '');
    }
  }

  function init() {
    addStyles();
    setSideVars();
    updateSideLayout();
    injectTitlebarButtons();
    var obs = new MutationObserver(function () { injectTitlebarButtons(); });
    obs.observe(document.body, { childList: true, subtree: true });
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('resize', function () {
      setSideVars();
      if (browserOpen) queueBrowserBounds();
      if (terminalOpen) fitActiveTerminal();
    });
    try {
      if (window.__TAURI__ && window.__TAURI__.event) {
        window.__TAURI__.event.listen('theta:browser', function (e) {
          var st = e.payload || {};
          if (st.type === 'open' || (st.type === 'state' && st.visible && !browserOpen)) {
            if (!browserOpen) showBrowser(st.url || '');
            else applyBrowserState(st);
          } else {
            applyBrowserState(st);
          }
        });
      }
    } catch (e) {}
    if (window.theta && window.theta.browser) {
      window.theta.browser.state().then(applyBrowserState).catch(function () {});
      window.setInterval(function () {
        if (!window.theta || !window.theta.browser) return;
        window.theta.browser.state().then(function (st) {
          if (!st) return;
          if (st.visible && st.url && !browserOpen) {
            showBrowser(st.url, true);
          } else if (browserOpen) {
            applyBrowserState(st);
            queueBrowserBounds();
          }
        }).catch(function () {});
      }, 400);
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();
})();
