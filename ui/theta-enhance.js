/* Theta UI enhancements (localization + skills search/archive) for the Rust build. */
(function () {
  'use strict';
  if (window.__thetaEnhanceLoaded) return;
  window.__thetaEnhanceLoaded = true;

  var I18N = window.THETA_I18N || { languages: [], translations: {} };
  var LANG_CODES = (I18N.languages || []).map(function (l) { return l.code; });
  if (!LANG_CODES.length) LANG_CODES = ['en', 'ru'];
  var DEFAULT_LANG = 'en';
  var currentLang = DEFAULT_LANG;
  try {
    var saved = localStorage.getItem('theta.lang');
    if (saved && LANG_CODES.indexOf(saved) >= 0) currentLang = saved;
  } catch (e) {}

  var settingsCache = null;
  var observer = null;
  var domBusy = false;
  var translateQueued = false;
  var skillsRefreshTimer = null;

  // ---------------------------------------------------------------------
  // Helpers
  // ---------------------------------------------------------------------

  function dictFor(lang) {
    return (I18N.translations && I18N.translations[lang]) || {};
  }

  function translateKey(key, lang) {
    if (!key) return null;
    if (lang === 'ru') return key;
    var d = dictFor(lang);
    if (Object.prototype.hasOwnProperty.call(d, key)) return d[key];
    var en = dictFor('en');
    if (Object.prototype.hasOwnProperty.call(en, key)) return en[key];
    return null;
  }

  function t(key) {
    var v = translateKey(key, currentLang);
    return v == null ? key : v;
  }

  var PATTERNS = [
    [/^Навык «(.+)» сохранён$/, 'Skill “$1” saved'],
    [/^Навык «(.+)» создан$/, 'Skill “$1” created'],
    [/^Навык «(.+)» удалён$/, 'Skill “$1” moved to archive'],
    [/^Навык «(.+)» импортирован в папку Theta\.$/, 'Skill “$1” imported into Theta.'],
    [/^Навык «(.+)» импортирован\.$/, 'Skill “$1” imported.'],
    [/^Мост «(.+)» сохранён$/, 'Bridge “$1” saved'],
    [/^Мост «(.+)» создан$/, 'Bridge “$1” created'],
    [/^Мост «(.+)» удалён$/, 'Bridge “$1” deleted'],
    [/^Папка навыков добавлена\.$/, 'Skill folder added.'],
    [/^Папка навыков убрана из списка$/, 'Skill folder removed from the list'],
    [/^Список навыков обновлён$/, 'Skill list refreshed'],
    [/^Мост ответил за (\d+) мс: ([\s\S]*)$/, 'Bridge replied in $1 ms: $2'],
    [/^Мост вернул пустой ответ\.$/, 'Bridge returned an empty reply.'],
    [/^Навык не найден\.$/, 'Skill not found.'],
    [/^Мост не найден\.$/, 'Bridge not found.'],
  ];

  function dynamicTranslate(source, lang) {
    if (lang === 'ru') return null;
    var key = normalizeSpace(source);
    for (var i = 0; i < PATTERNS.length; i++) {
      var m = PATTERNS[i][0].exec(key);
      if (m) {
        var out = PATTERNS[i][1];
        for (var j = 1; j < m.length; j++) out = out.split('$' + j).join(m[j]);
        return out;
      }
    }
    return null;
  }

  function normalizeSpace(s) {
    return String(s == null ? '' : s).replace(/\s+/g, ' ').trim();
  }

  function translateSource(source, lang) {
    var key = normalizeSpace(source);
    if (!key) return source;
    var out = null;
    if (lang === 'ru') out = key;
    else {
      out = translateKey(key, lang);
      if (out == null) out = dynamicTranslate(key, lang);
      if (out == null) out = key;
    }
    if (out === key && source === out) return source;
    var lead = source.match(/^\s*/)[0];
    var trail = source.match(/\s*$/)[0];
    return lead + out + trail;
  }

  function errorText(err) {
    if (err == null) return 'Error';
    if (typeof err === 'string') return err;
    return err.message || String(err);
  }

  // ---------------------------------------------------------------------
  // DOM translation
  // ---------------------------------------------------------------------

  var SKIP_ELEMENT_SELECTOR = 'script,style,noscript,template,[data-no-i18n],.theta-toast,.cm-editor,.markdown,.assistant-content,.user-text,.tool-result,.tool-card-result,.reasoning-content,.session-item,.chat-messages,.chat-header-title,.message-content,.msg-content,.theta-skill-archive,.theta-skill-toolbar';
  var SKIP_TEXT_SELECTOR = SKIP_ELEMENT_SELECTOR + ',textarea,pre,code';
  var ATTRS = ['placeholder', 'title', 'aria-label', 'alt'];
  var originals = new WeakMap();
  var attrOriginals = new WeakMap();

  function translateTextNode(node, lang) {
    var rec = originals.get(node);
    var cur = node.nodeValue || '';
    if (!rec) {
      rec = { orig: cur, out: cur };
      originals.set(node, rec);
    } else if (cur !== rec.out && cur !== rec.orig) {
      // The app updated this text node (React re-render / streaming status).
      rec.orig = cur;
    }
    if (!rec.orig.trim()) return;
    var next = translateSource(rec.orig, lang);
    rec.out = next;
    if (next !== cur) node.nodeValue = next;
  }

  function translateElementAttrs(el, lang) {
    var map = attrOriginals.get(el);
    if (!map) {
      map = {};
      attrOriginals.set(el, map);
    }
    for (var i = 0; i < ATTRS.length; i++) {
      var name = ATTRS[i];
      if (!el.hasAttribute || !el.hasAttribute(name)) continue;
      var cur = el.getAttribute(name);
      var rec = map[name];
      if (!rec) {
        rec = { orig: cur, out: cur };
        map[name] = rec;
      } else if (cur !== rec.out && cur !== rec.orig) {
        rec.orig = cur;
      }
      if (!rec.orig || !String(rec.orig).trim()) continue;
      var next = translateSource(String(rec.orig), lang);
      rec.out = next;
      if (next !== cur) el.setAttribute(name, next);
    }
  }

  function walkTranslate(root, lang) {
    if (!root) return;
    var start = root.nodeType === 1 ? root : document.body;
    if (!start) return;
    var walker = document.createTreeWalker(start, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode: function (node) {
        if (node.nodeType === 1) {
          if (node.matches && node.matches(SKIP_ELEMENT_SELECTOR)) return NodeFilter.FILTER_REJECT;
          return NodeFilter.FILTER_ACCEPT;
        }
        var p = node.parentElement;
        if (p && p.closest && p.closest(SKIP_TEXT_SELECTOR)) return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      },
    });
    var node = walker.nextNode();
    while (node) {
      if (node.nodeType === 1) translateElementAttrs(node, lang);
      else translateTextNode(node, lang);
      node = walker.nextNode();
    }
  }

  function runTranslation() {
    translateQueued = false;
    if (!document.body) return;
    document.documentElement.lang = currentLang;
    stopObserver();
    domBusy = true;
    try {
      walkTranslate(document.body, currentLang);
      refreshEnhancedLabels();
    } catch (e) {
      // never break the app because of translation
    } finally {
      domBusy = false;
      startObserver();
    }
  }

  function scheduleTranslation() {
    if (translateQueued || domBusy) return;
    translateQueued = true;
    requestAnimationFrame(runTranslation);
  }

  function isEnhanceMutation(m) {
    var target = m.target;
    var el = target && target.nodeType === 1 ? target : target && target.parentElement;
    if (el && el.closest && el.closest('.theta-enhance-wrap,.theta-toast,[data-no-i18n]')) return true;
    // Streaming chat content / code editor mutations do not affect UI chrome;
    // skip them so long answers do not retranslate the page on every token.
    if (el && el.closest && el.closest('.assistant-content,.user-text,.tool-result,.tool-card-result,.reasoning-content,.markdown,.session-item,.chat-header-title,.cm-editor')) return true;
    if (m.type === 'childList') {
      var added = m.addedNodes || [];
      if (added.length > 0) {
        var allEnhance = true;
        for (var i = 0; i < added.length; i++) {
          var n = added[i];
          if (n.nodeType !== 1 || !n.matches || !n.matches('.theta-enhance-wrap,.theta-toast')) {
            allEnhance = false;
            break;
          }
        }
        if (allEnhance) return true;
      }
    }
    return false;
  }

  function startObserver() {
    if (observer) {
      try { observer.takeRecords(); } catch (e) {}
      return;
    }
    observer = new MutationObserver(function (mutations) {
      if (domBusy) return;
      var relevant = false;
      for (var i = 0; i < mutations.length; i++) {
        if (isEnhanceMutation(mutations[i])) continue;
        relevant = true;
        break;
      }
      if (relevant) {
        scheduleTranslation();
        scheduleEnhance();
      }
    });
    observer.observe(document.documentElement, { childList: true, subtree: true, characterData: true });
  }

  function stopObserver() {
    if (observer) {
      try { observer.disconnect(); } catch (e) {}
      observer = null;
    }
  }

  // ---------------------------------------------------------------------
  // Toast
  // ---------------------------------------------------------------------

  var toastTimer = null;
  function showToast(message, isError) {
    try {
      var el = document.querySelector('.theta-toast');
      if (!el) {
        el = document.createElement('div');
        el.className = 'theta-toast';
        el.setAttribute('data-no-i18n', '');
        document.body.appendChild(el);
      }
      el.textContent = message;
      el.classList.toggle('error', Boolean(isError));
      el.classList.add('show');
      clearTimeout(toastTimer);
      toastTimer = setTimeout(function () { el.classList.remove('show'); }, 2600);
    } catch (e) {}
  }

  // ---------------------------------------------------------------------
  // Language selector in Interface settings
  // ---------------------------------------------------------------------

  function languageName(code) {
    for (var i = 0; i < I18N.languages.length; i++) if (I18N.languages[i].code === code) return I18N.languages[i].name;
    return code;
  }

  function ensureLanguageSection() {
    var pane = document.querySelector('.settings-screen .pane-scroll');
    if (!pane) return;
    if (!pane.querySelector('[data-testid="theme-light"]') && !pane.querySelector('[data-testid="color-theme-theta"]')) return;
    if (pane.querySelector('.theta-lang-section')) return;
    var section = document.createElement('section');
    section.className = 'settings-section theta-lang-section theta-enhance-wrap';
    section.setAttribute('data-no-i18n', '');
    section.setAttribute('data-testid', 'language-section');
    section.innerHTML =
      '<div class="settings-section-title theta-lang-title"></div>' +
      '<div class="form-grid two"><label class="field">' +
      '<span class="field-label theta-lang-label"></span>' +
      '<select class="theta-select" data-testid="language-select" aria-label="Interface language"></select>' +
      '<span class="field-hint theta-lang-hint"></span>' +
      '</label></div>';
    var select = section.querySelector('select');
    for (var i = 0; i < I18N.languages.length; i++) {
      var opt = document.createElement('option');
      opt.value = I18N.languages[i].code;
      opt.textContent = I18N.languages[i].name;
      select.appendChild(opt);
    }
    select.value = currentLang;
    select.addEventListener('change', function () {
      setLanguageFromUi(select.value);
    });
    var first = pane.querySelector('.settings-section');
    if (first && first.parentNode === pane) pane.insertBefore(section, first);
    else {
      var head = pane.querySelector('.pane-head');
      if (head && head.nextSibling) pane.insertBefore(section, head.nextSibling);
      else pane.appendChild(section);
    }
    updateLanguageSectionLabels();
  }

  function updateLanguageSectionLabels() {
    var section = document.querySelector('.theta-lang-section');
    if (!section) return;
    var title = section.querySelector('.theta-lang-title');
    var label = section.querySelector('.theta-lang-label');
    var hint = section.querySelector('.theta-lang-hint');
    var select = section.querySelector('select');
    if (title) title.textContent = t('Язык');
    if (label) label.textContent = t('Язык интерфейса');
    if (hint) hint.textContent = t('Выберите язык интерфейса. По умолчанию — английский.');
    if (select && select.value !== currentLang) select.value = currentLang;
  }

  function setLanguageFromUi(code) {
    if (LANG_CODES.indexOf(code) < 0) return;
    currentLang = code;
    try { localStorage.setItem('theta.lang', code); } catch (e) {}
    if (window.theta && window.theta.settings) {
      window.theta.settings
        .update({ language: code })
        .then(function (updated) {
          if (updated) settingsCache = updated;
          runTranslation();
          refreshEnhancedLabels();
        })
        .catch(function () {
          runTranslation();
          refreshEnhancedLabels();
        });
    } else {
      runTranslation();
      refreshEnhancedLabels();
    }
  }

  // ---------------------------------------------------------------------
  // Skills: search, archive, one-click install
  // ---------------------------------------------------------------------

  var skillsPane = null;
  var lastArchiveSignature = '';
  var remounting = false;

  function findSkillsPane() {
    var btn = document.querySelector('.settings-screen [data-testid="add-skill"]');
    if (!btn) return null;
    return btn.closest('.pane-scroll');
  }

  function iconSvg(kind, size) {
    var s = size || 14;
    if (kind === 'archive') {
      return '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="4" rx="1"></rect><path d="M5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8"></path><path d="M10 12h4"></path></svg>';
    }
    if (kind === 'install') {
      return '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12"></path><path d="m7 10 5 5 5-5"></path><path d="M5 21h14"></path></svg>';
    }
    if (kind === 'search') {
      return '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"></circle><path d="m20 20-3.2-3.2"></path></svg>';
    }
    if (kind === 'skill') {
      return '<svg width="' + s + '" height="' + s + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m15 4 5 5L9 20H4v-5z"></path><path d="m13 6 5 5"></path></svg>';
    }
    return '';
  }

  function ensureSkillsUi() {
    var pane = findSkillsPane();
    if (!pane) {
      skillsPane = null;
      return;
    }
    skillsPane = pane;
    domBusy = true;
    try {
      var note = pane.querySelector('.settings-note');
      var toolbar = pane.querySelector('.theta-skill-toolbar');
      if (!toolbar && note) {
        toolbar = document.createElement('div');
        toolbar.className = 'theta-skill-toolbar theta-enhance-wrap';
        toolbar.setAttribute('data-no-i18n', '');
        toolbar.innerHTML =
          '<div class="theta-search-box">' + iconSvg('search', 15) +
          '<input type="search" class="theta-search-input" data-testid="skill-search" autocomplete="off" spellcheck="false" />' +
          '</div><span class="theta-search-count" data-testid="skill-search-count"></span>';
        note.parentNode.insertBefore(toolbar, note);
        var search = toolbar.querySelector('input');
        search.addEventListener('input', applySkillSearch);
      }

      var list = pane.querySelector('.skills-list');
      var empty = pane.querySelector('.skills-empty');
      var archive = pane.querySelector('.theta-skill-archive');
      if (!archive) {
        archive = document.createElement('div');
        archive.className = 'theta-skill-archive theta-enhance-wrap';
        archive.setAttribute('data-no-i18n', '');
        archive.setAttribute('data-testid', 'skill-archive');
        archive.innerHTML =
          '<div class="theta-archive-head">' +
          '<div class="theta-archive-heading"><span class="theta-archive-icon">' + iconSvg('archive', 17) + '</span>' +
          '<div><div class="theta-archive-title"></div><div class="theta-archive-sub"></div></div></div>' +
          '<div class="theta-search-box theta-archive-search-box">' + iconSvg('search', 15) +
          '<input type="search" class="theta-search-input" data-testid="archive-search" autocomplete="off" spellcheck="false" />' +
          '</div></div>' +
          '<div class="theta-archive-list" data-testid="archived-skill-list"></div>';
        var anchor = list || empty;
        if (anchor && anchor.parentNode === pane) pane.insertBefore(archive, anchor.nextSibling);
        else if (note && note.parentNode === pane) pane.insertBefore(archive, note.nextSibling);
        else pane.appendChild(archive);
        var archSearch = archive.querySelector('[data-testid="archive-search"]');
        archSearch.addEventListener('input', applyArchiveSearch);
      }

      // Add an archive button to every skill card that has no built-in delete button.
      var cards = pane.querySelectorAll('.skill-card[data-skill-name]');
      for (var i = 0; i < cards.length; i++) {
        var card = cards[i];
        var actions = card.querySelector('.skill-card-actions');
        if (!actions) continue;
        if (actions.querySelector('[data-testid="delete-skill"]') || actions.querySelector('.theta-archive-btn')) continue;
        var name = card.getAttribute('data-skill-name') || '';
        var btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'icon-btn theta-archive-btn theta-enhance-wrap';
        btn.setAttribute('data-testid', 'archive-skill');
        btn.setAttribute('data-no-i18n', '');
        btn.setAttribute('data-skill-name', name);
        btn.innerHTML = iconSvg('archive', 15);
        btn.addEventListener('click', (function (nm) {
          return function () { archiveSkillByName(nm); };
        })(name));
        actions.appendChild(btn);
      }

      // Existing delete flow on editable skills: refresh archive after confirmation.
      if (!pane.__thetaDeleteHooked) {
        pane.__thetaDeleteHooked = true;
        pane.addEventListener('click', function (ev) {
          var tgt = ev.target;
          if (!tgt || !tgt.closest) return;
          if (tgt.closest('[data-testid="delete-skill"]') || tgt.closest('.provider-confirm .btn-danger')) {
            scheduleSkillsRefresh(700);
          }
        });
      }

      updateSkillsLabels();
      renderArchive();
      applySkillSearch();
      applyArchiveSearch();
    } catch (e) {
      // ignore enhancement errors
    } finally {
      domBusy = false;
    }
  }

  function updateSkillsLabels() {
    if (!skillsPane) return;
    var search = skillsPane.querySelector('[data-testid="skill-search"]');
    if (search) search.setAttribute('placeholder', t('Поиск по навыкам…'));
    var archSearch = skillsPane.querySelector('[data-testid="archive-search"]');
    if (archSearch) archSearch.setAttribute('placeholder', t('Поиск по архиву…'));
    var title = skillsPane.querySelector('.theta-archive-title');
    if (title) title.textContent = t('Архив');
    var sub = skillsPane.querySelector('.theta-archive-sub');
    if (sub) sub.textContent = t('Скрытые и удалённые навыки. Установите любой одним нажатием.');
    var btns = skillsPane.querySelectorAll('.theta-archive-btn');
    for (var i = 0; i < btns.length; i++) {
      btns[i].setAttribute('title', t('Переместить в архив'));
      btns[i].setAttribute('aria-label', t('Переместить в архив'));
    }
  }

  function findSkillByName(name) {
    if (!settingsCache || !Array.isArray(settingsCache.skills)) return null;
    for (var i = 0; i < settingsCache.skills.length; i++) {
      if (settingsCache.skills[i].name === name) return settingsCache.skills[i];
    }
    return null;
  }

  function archiveSkillByName(name) {
    var skill = findSkillByName(name);
    if (!skill) return;
    archiveSkill(skill.id);
  }

  function archiveSkill(id) {
    if (!window.theta || !window.theta.settings) return;
    window.theta.settings
      .deleteSkill(id)
      .then(function (updated) {
        settingsCache = updated;
        showToast(t('Навык перемещён в архив'), false);
        remountSkillsTab();
      })
      .catch(function (err) {
        showToast(errorText(err), true);
      });
  }

  function installArchived(item) {
    if (!window.theta || !window.theta.settings || !item) return;
    window.theta.settings
      .installArchivedSkill(item.id)
      .then(function (updated) {
        settingsCache = updated;
        showToast(t('Навык установлен из архива'), false);
        remountSkillsTab();
      })
      .catch(function (err) {
        showToast(errorText(err), true);
      });
  }

  function remountSkillsTab() {
    if (remounting) return;
    remounting = true;
    var other = document.querySelector('[data-testid="settings-tab-servers"]');
    var skills = document.querySelector('[data-testid="settings-tab-skills"]');
    if (other && skills) {
      other.click();
      setTimeout(function () {
        skills.click();
        remounting = false;
        scheduleEnhance(80);
      }, 70);
    } else {
      remounting = false;
      scheduleSkillsRefresh(50);
    }
  }

  function scheduleSkillsRefresh(delay) {
    clearTimeout(skillsRefreshTimer);
    skillsRefreshTimer = setTimeout(refreshSkillsData, typeof delay === 'number' ? delay : 200);
  }

  function refreshSkillsData() {
    if (!window.theta || !window.theta.settings) return;
    window.theta.settings
      .refreshSkills()
      .then(function (updated) {
        settingsCache = updated;
        if (findSkillsPane()) {
          domBusy = true;
          try {
            updateSkillsLabels();
            renderArchive();
            applySkillSearch();
            applyArchiveSearch();
          } finally {
            domBusy = false;
          }
        }
      })
      .catch(function () {});
  }

  function renderArchive() {
    if (!skillsPane) return;
    var list = skillsPane.querySelector('[data-testid="archived-skill-list"]');
    if (!list) return;
    var archived = (settingsCache && Array.isArray(settingsCache.archivedSkills)) ? settingsCache.archivedSkills : [];
    var sig = archived.map(function (a) { return a.id + '|' + a.name + '|' + a.description; }).join('\n');
    if (sig === lastArchiveSignature) return;
    lastArchiveSignature = sig;
    domBusy = true;
    try {
      list.innerHTML = '';
      if (!archived.length) {
        var empty = document.createElement('div');
        empty.className = 'theta-archive-empty';
        empty.textContent = t('В архиве пока пусто');
        list.appendChild(empty);
      } else {
        for (var i = 0; i < archived.length; i++) {
          var item = archived[i];
          var card = document.createElement('div');
          card.className = 'theta-archive-card';
          card.setAttribute('data-testid', 'archived-skill-card');
          card.setAttribute('data-skill-name', item.name);
          card.setAttribute('data-archive-id', item.id);
          var icon = document.createElement('span');
          icon.className = 'theta-archive-card-icon';
          icon.innerHTML = iconSvg('skill', 16);
          var text = document.createElement('div');
          text.className = 'theta-archive-card-text';
          var titleRow = document.createElement('div');
          titleRow.className = 'theta-archive-card-title';
          var strong = document.createElement('strong');
          strong.textContent = item.name;
          titleRow.appendChild(strong);
          var badge = document.createElement('span');
          badge.className = 'theta-archive-badge';
          badge.textContent = t('Архив');
          titleRow.appendChild(badge);
          if (item.files && item.files.length) {
            var files = document.createElement('span');
            files.className = 'theta-archive-files';
            files.textContent = item.files.length + ' ' + (item.files.length === 1 ? 'file' : 'files');
            titleRow.appendChild(files);
          }
          text.appendChild(titleRow);
          if (item.description) {
            var desc = document.createElement('p');
            desc.textContent = item.description;
            text.appendChild(desc);
          }
          var meta = document.createElement('span');
          meta.className = 'theta-archive-path';
          meta.textContent = item.dir || '';
          meta.title = item.dir || '';
          text.appendChild(meta);
          var btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'btn btn-primary btn-sm theta-install-btn';
          btn.setAttribute('data-testid', 'install-archived-skill');
          btn.innerHTML = iconSvg('install', 14) + '<span></span>';
          btn.querySelector('span').textContent = t('Установить');
          btn.addEventListener('click', (function (it) {
            return function () { installArchived(it); };
          })(item));
          card.appendChild(icon);
          card.appendChild(text);
          card.appendChild(btn);
          list.appendChild(card);
        }
      }
      applyArchiveSearch();
    } finally {
      domBusy = false;
    }
  }

  function applySkillSearch() {
    if (!skillsPane) return;
    var input = skillsPane.querySelector('[data-testid="skill-search"]');
    var count = skillsPane.querySelector('[data-testid="skill-search-count"]');
    if (!input) return;
    var q = input.value.trim().toLowerCase();
    var cards = skillsPane.querySelectorAll('.skill-card[data-skill-name]');
    var visible = 0;
    for (var i = 0; i < cards.length; i++) {
      var card = cards[i];
      var descEl = card.querySelector('.skill-card-desc');
      var filesEl = card.querySelector('.skill-files');
      var hay = (
        (card.getAttribute('data-skill-name') || '') + ' ' +
        (descEl ? descEl.textContent || '' : '') + ' ' +
        (filesEl ? filesEl.textContent || '' : '')
      ).toLowerCase();
      var show = !q || hay.indexOf(q) >= 0;
      card.style.display = show ? '' : 'none';
      if (show) visible++;
    }
    if (count) count.textContent = q ? visible + ' / ' + cards.length : '';
    var noRes = skillsPane.querySelector('.theta-skill-no-results');
    if (cards.length > 0 && visible === 0) {
      if (!noRes) {
        noRes = document.createElement('div');
        noRes.className = 'theta-skill-no-results theta-enhance-wrap';
        noRes.setAttribute('data-no-i18n', '');
        var list = skillsPane.querySelector('.skills-list');
        if (list && list.parentNode) list.parentNode.insertBefore(noRes, list.nextSibling);
      }
      noRes.textContent = t('Ничего не найдено');
      noRes.style.display = '';
    } else if (noRes) {
      noRes.style.display = 'none';
    }
  }

  function applyArchiveSearch() {
    if (!skillsPane) return;
    var input = skillsPane.querySelector('[data-testid="archive-search"]');
    var list = skillsPane.querySelector('[data-testid="archived-skill-list"]');
    if (!input || !list) return;
    var q = input.value.trim().toLowerCase();
    var cards = list.querySelectorAll('.theta-archive-card');
    var visible = 0;
    for (var i = 0; i < cards.length; i++) {
      var hay = ((cards[i].getAttribute('data-skill-name') || '') + ' ' + (cards[i].textContent || '')).toLowerCase();
      var show = !q || hay.indexOf(q) >= 0;
      cards[i].style.display = show ? '' : 'none';
      if (show) visible++;
    }
    var empty = list.querySelector('.theta-archive-empty');
    if (cards.length === 0) {
      if (!empty) {
        empty = document.createElement('div');
        empty.className = 'theta-archive-empty';
        list.appendChild(empty);
      }
      empty.textContent = t('В архиве пока пусто');
      empty.style.display = '';
    } else if (visible === 0) {
      if (empty) {
        empty.textContent = t('Ничего не найдено');
        empty.style.display = '';
      }
    } else if (empty) {
      empty.style.display = 'none';
    }
  }

  // ---------------------------------------------------------------------
  // Schedule enhancements
  // ---------------------------------------------------------------------

  var enhanceQueued = false;
  function scheduleEnhance(delay) {
    if (enhanceQueued) return;
    enhanceQueued = true;
    setTimeout(function () {
      enhanceQueued = false;
      if (domBusy) return;
      domBusy = true;
      try {
        ensureLanguageSection();
        ensureSkillsUi();
      } finally {
        domBusy = false;
      }
    }, typeof delay === 'number' ? delay : 60);
  }

  function refreshEnhancedLabels() {
    updateLanguageSectionLabels();
    if (skillsPane && document.body.contains(skillsPane)) {
      updateSkillsLabels();
      if (skillsPane.querySelector('.theta-skill-archive')) {
        lastArchiveSignature = '';
        renderArchive();
        applySkillSearch();
        applyArchiveSearch();
      }
    }
  }

  function injectStyles() {
    if (document.getElementById('theta-enhance-style')) return;
    var style = document.createElement('style');
    style.id = 'theta-enhance-style';
    style.textContent = [
      '.theta-select{height:36px;width:100%;max-width:380px;border-radius:8px;border:1px solid var(--border);background:var(--surface);color:var(--text);padding:0 10px;font-size:13px;font-family:var(--font-ui);outline:none}',
      '.theta-select:focus{border-color:var(--border-strong)}',
      '.theta-enhance-wrap{box-sizing:border-box}',
      '.theta-skill-toolbar{display:flex;align-items:center;gap:10px;margin:12px 0 2px}',
      '.theta-search-box{position:relative;display:flex;align-items:center;flex:1 1 auto;max-width:440px;min-width:0}',
      '.theta-search-box>svg{position:absolute;left:10px;color:var(--text-3);pointer-events:none}',
      '.theta-search-input{width:100%;height:34px;border-radius:8px;border:1px solid var(--border);background:var(--surface);color:var(--text);padding:0 10px 0 32px;font-size:12.6px;font-family:var(--font-ui);outline:none}',
      '.theta-search-input::placeholder{color:var(--text-3)}',
      '.theta-search-input:focus{border-color:var(--border-strong)}',
      '.theta-search-count{font-family:var(--font-mono);font-size:11px;color:var(--text-3);white-space:nowrap}',
      '.theta-skill-no-results{margin-top:10px;padding:14px;border:1px dashed var(--border-strong);border-radius:10px;color:var(--text-3);font-size:12.4px;text-align:center}',
      '.theta-archive-btn{flex:0 0 auto}',
      '.theta-skill-archive{margin-top:20px;border:1px solid var(--border);border-radius:12px;background:var(--surface);padding:12px}',
      '.theta-archive-head{display:flex;align-items:flex-start;justify-content:space-between;gap:12px;flex-wrap:wrap;margin-bottom:10px}',
      '.theta-archive-heading{display:flex;align-items:flex-start;gap:9px;min-width:220px;flex:1 1 260px}',
      '.theta-archive-icon{width:30px;height:30px;flex:0 0 30px;display:grid;place-items:center;border-radius:8px;background:var(--surface-2);border:1px solid var(--border);color:var(--text-2)}',
      '.theta-archive-title{font-size:12.8px;font-weight:600;color:var(--text);margin-bottom:3px}',
      '.theta-archive-sub{font-size:11.5px;line-height:1.45;color:var(--text-3)}',
      '.theta-archive-search-box{flex:0 1 260px;max-width:280px}',
      '.theta-archive-list{display:flex;flex-direction:column;gap:8px}',
      '.theta-archive-empty{padding:12px;border:1px dashed var(--border);border-radius:9px;color:var(--text-3);font-size:12px;text-align:center}',
      '.theta-archive-card{display:flex;align-items:flex-start;gap:10px;border:1px solid var(--border);border-radius:10px;padding:10px;background:var(--bg-elev)}',
      '.theta-archive-card-icon{width:28px;height:28px;flex:0 0 28px;display:grid;place-items:center;border-radius:7px;background:var(--surface);border:1px solid var(--border);color:var(--text-3)}',
      '.theta-archive-card-text{flex:1;min-width:0}',
      '.theta-archive-card-title{display:flex;align-items:center;flex-wrap:wrap;gap:6px;margin-bottom:2px}',
      '.theta-archive-card-title strong{font-size:12.8px;font-weight:600;color:var(--text)}',
      '.theta-archive-badge{font-size:10.2px;padding:1px 5px;border-radius:4px;background:var(--surface-2);border:1px solid var(--border);color:var(--text-3)}',
      '.theta-archive-files{font-size:10.4px;color:var(--text-3)}',
      '.theta-archive-card-text p{margin:2px 0 4px;font-size:11.8px;line-height:1.45;color:var(--text-2)}',
      '.theta-archive-path{display:block;font-family:var(--font-mono);font-size:10.2px;color:var(--text-3);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}',
      '.theta-install-btn{flex:0 0 auto;gap:5px}',
      '.theta-toast{position:fixed;right:18px;bottom:18px;z-index:99999;max-width:min(420px,80vw);padding:9px 13px;border-radius:9px;border:1px solid var(--border-strong);background:var(--surface);color:var(--text);box-shadow:var(--shadow);font-size:12.4px;line-height:1.4;opacity:0;transform:translateY(6px);transition:opacity .15s,transform .15s;pointer-events:none}',
      '.theta-toast.show{opacity:1;transform:translateY(0)}',
      '.theta-toast.error{border-color:color-mix(in srgb,var(--red) 35%,var(--border))}',
      'html[lang="zh"] body,html[lang="ja"] body,html[lang="ko"] body{font-family:"Inter Variable","Microsoft YaHei UI","Microsoft YaHei","Yu Gothic UI","Meiryo","Malgun Gothic",sans-serif}',
      '@media (max-width:960px){.theta-archive-search-box{flex:1 1 100%;max-width:none}.theta-archive-card{flex-wrap:wrap}.theta-install-btn{margin-left:38px}}',
    ].join('\n');
    document.head.appendChild(style);
  }

  // ---------------------------------------------------------------------
  // Boot
  // ---------------------------------------------------------------------

  function boot() {
    injectStyles();
    document.documentElement.lang = currentLang;
    // Translate immediately with the stored/default language, then read the
    // persisted language (and archived skills) from settings.
    runTranslation();
    startObserver();
    scheduleEnhance(30);
    if (window.theta && window.theta.settings && window.theta.settings.refreshSkills) {
      window.theta.settings
        .refreshSkills()
        .then(function (s) {
          settingsCache = s || null;
          var lang = s && typeof s.language === 'string' && LANG_CODES.indexOf(s.language) >= 0 ? s.language : null;
          if (lang && lang !== currentLang) {
            currentLang = lang;
            try { localStorage.setItem('theta.lang', lang); } catch (e) {}
          }
          document.documentElement.lang = currentLang;
          runTranslation();
          scheduleEnhance(60);
        })
        .catch(function () {});
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
  else boot();
})();
