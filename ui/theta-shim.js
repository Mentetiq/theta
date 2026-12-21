/* Theta Rust bridge: exposes the same window.theta API as the Electron preload. */
(function () {
  const T = window.__TAURI__;
  if (!T) {
    console.error('Tauri API is not available');
    return;
  }
  const invoke = T.core.invoke;
  const call = (cmd, ...args) => invoke('api', { cmd, args });

  const eventListeners = new Set();
  T.event.listen('theta:event', (e) => {
    for (const listener of Array.from(eventListeners)) {
      try {
        listener(e.payload);
      } catch (err) {
        console.error(err);
      }
    }
  });

  const maxListeners = new Set();
  let lastMax = null;
  window.setInterval(async () => {
    try {
      const m = Boolean(await call('app:isMaximized'));
      if (lastMax === null) {
        lastMax = m;
        return;
      }
      if (m !== lastMax) {
        lastMax = m;
        for (const l of Array.from(maxListeners)) {
          try {
            l(m);
          } catch (err) {
            console.error(err);
          }
        }
      }
    } catch {
      // ignore
    }
  }, 450);

  window.theta = {
    bootstrap: () => call('bootstrap'),
    onEvent: (listener) => {
      eventListeners.add(listener);
      return () => eventListeners.delete(listener);
    },
    settings: {
      get: () => call('settings:get'),
      update: (patch) => call('settings:update', patch),
      saveProvider: (input) => call('settings:saveProvider', input),
      deleteProvider: (id) => call('settings:deleteProvider', id),
      importOpencode: () => call('settings:importOpencode'),
      detectOllama: () => call('settings:detectOllama'),
      fetchModels: (input) => call('settings:fetchModels', input),
      setActiveModel: (model) => call('settings:setActiveModel', model),
      connectOpenCode: (activate) => call('settings:connectOpenCode', activate !== false),
      bridgeInfo: () => call('settings:bridgeInfo'),
      saveBridgeConfig: (input) => call('settings:saveBridgeConfig', input),
      createSkill: (input) => call('settings:createSkill', input),
      updateSkill: (input) => call('settings:updateSkill', input),
      deleteSkill: (id) => call('settings:deleteSkill', id),
      toggleSkill: (id, enabled) => call('settings:toggleSkill', id, enabled),
      installArchivedSkill: (id) => call('settings:installArchivedSkill', id),
      importSkillFolder: () => call('settings:importSkillFolder'),
      addSkillDir: () => call('settings:addSkillDir'),
      removeSkillDir: (dir) => call('settings:removeSkillDir', dir),
      openSkillDir: (dir) => call('settings:openSkillDir', dir === undefined ? null : dir),
      refreshSkills: () => call('settings:refreshSkills'),
      probeBridge: (input) => call('settings:probeBridge', input),
      saveCustomBridge: (input) => call('settings:saveCustomBridge', input),
      deleteCustomBridge: (id) => call('settings:deleteCustomBridge', id),
      toggleCustomBridge: (id, enabled) => call('settings:toggleCustomBridge', id, enabled),
      probeMcpServer: (input) => call('settings:probeMcpServer', input),
      saveMcpServer: (input) => call('settings:saveMcpServer', input),
      deleteMcpServer: (id) => call('settings:deleteMcpServer', id),
      toggleMcpServer: (id, enabled) => call('settings:toggleMcpServer', id, enabled),
    },
    workspace: {
      choose: () => call('workspace:choose'),
      remember: (path) => call('workspace:remember', path),
    },
    sessions: {
      get: (id) => call('sessions:get', id),
      list: () => call('sessions:list'),
      delete: (id) => call('sessions:delete', id),
      rename: (id, title) => call('sessions:rename', id, title),
      clearAll: () => call('sessions:clearAll'),
      exportDialog: (id) => call('sessions:exportDialog', id === undefined ? null : id),
      importDialog: () => call('sessions:importDialog'),
      exportData: (id) => call('sessions:exportData', id === undefined ? null : id),
      importData: (json) => call('sessions:importData', json),
    },
    agent: {
      send: (input) => call('agent:send', input),
      edit: (input) => call('agent:edit', input),
      abort: (sessionId) => call('agent:abort', sessionId),
      approve: (input) => call('agent:approve', input),
    },
    files: {
      tree: (workspace, path) => call('files:tree', workspace, path === undefined ? '' : path),
      read: (workspace, path) => call('files:read', workspace, path),
      write: (workspace, path, content) => call('files:write', workspace, path, content),
      find: (workspace, query) => call('files:find', workspace, query),
    },
    changes: {
      revert: (sessionId, changeId) => call('changes:revert', sessionId, changeId),
    },
    terminal: {
      run: (input) => call('terminal:run', input),
      stop: (executionId) => call('terminal:stop', executionId),
    },
    net: {
      check: () => call('net:check'),
    },
    browser: {
      open: (url) => call('browser:open', url),
      navigate: (url) => call('browser:navigate', url),
      setBounds: (bounds) => call('browser:setBounds', bounds),
      back: () => call('browser:back'),
      forward: () => call('browser:forward'),
      reload: () => call('browser:reload'),
      stop: () => call('browser:stop'),
      state: () => call('browser:state'),
      close: () => call('browser:close'),
    },
    pty: {
      create: (input) => call('pty:create', input),
      write: (id, data) => call('pty:write', id, data),
      resize: (id, cols, rows) => call('pty:resize', id, cols, rows),
      kill: (id) => call('pty:kill', id),
    },
    app: {
      info: () => call('app:info'),
      openDataDir: () => call('app:openDataDir'),
      enablePortableData: () => call('app:enablePortableData'),
      restart: () => call('app:restart'),
      minimize: () => {
        void call('app:minimize');
      },
      toggleMaximize: () => {
        void call('app:toggleMaximize');
      },
      close: () => {
        void call('app:close');
      },
      isMaximized: () => call('app:isMaximized'),
      onMaximizeChange: (listener) => {
        maxListeners.add(listener);
        return () => maxListeners.delete(listener);
      },
    },
  };

  // Native window dragging and resizing for the frameless Tauri window.
  window.addEventListener('DOMContentLoaded', () => {
    document.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      const t = e.target instanceof Element ? e.target : null;
      if (!t) return;
      if (t.closest('button, input, textarea, select, a, [role="button"], .workspace-pill, .workspace-menu, .titlebar-icon-btn, .window-btn, .theta-resize')) return;
      if (t.closest('.titlebar-drag, .titlebar')) {
        void call('window:drag');
      }
    });
    document.addEventListener('dblclick', (e) => {
      const t = e.target instanceof Element ? e.target : null;
      if (!t) return;
      if (t.closest('button, input, textarea, a, .workspace-pill, .titlebar-icon-btn, .theta-resize')) return;
      if (t.closest('.titlebar-drag, .titlebar')) {
        void call('app:toggleMaximize');
      }
    });

    const style = document.createElement('style');
    style.textContent = `
      .theta-resize{position:fixed;z-index:99999;touch-action:none}
      .theta-resize.n{top:0;left:8px;right:8px;height:4px;cursor:ns-resize}
      .theta-resize.s{bottom:0;left:8px;right:8px;height:5px;cursor:ns-resize}
      .theta-resize.e{right:0;top:8px;bottom:8px;width:4px;cursor:ew-resize}
      .theta-resize.w{left:0;top:8px;bottom:8px;width:4px;cursor:ew-resize}
      .theta-resize.ne{top:0;right:0;width:10px;height:10px;cursor:nesw-resize}
      .theta-resize.nw{top:0;left:0;width:10px;height:10px;cursor:nwse-resize}
      .theta-resize.se{bottom:0;right:0;width:10px;height:10px;cursor:nwse-resize}
      .theta-resize.sw{bottom:0;left:0;width:10px;height:10px;cursor:nesw-resize}
    `;
    document.head.appendChild(style);
    const dirs = { n: 'North', s: 'South', e: 'East', w: 'West', ne: 'NorthEast', nw: 'NorthWest', se: 'SouthEast', sw: 'SouthWest' };
    for (const [k, dir] of Object.entries(dirs)) {
      const el = document.createElement('div');
      el.className = `theta-resize ${k}`;
      el.addEventListener('mousedown', async (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.stopPropagation();
        try {
          const win = T.window.getCurrentWindow();
          if (win && typeof win.startResizeDragging === 'function') {
            await win.startResizeDragging(dir);
          }
        } catch (err) {
          console.error(err);
        }
      });
      document.body.appendChild(el);
    }
  });
})();
