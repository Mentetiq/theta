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
  var projectList = [];
  var appInfoCache = null;
  var portablePending = null;
  var portableBusy = false;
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

  window.__thetaT = function (s) { return t(s); };

  var PATTERNS = [
    [/^Навык «(.+)» сохранён$/, { en: 'Skill “$1” saved' }],
    [/^Навык «(.+)» создан$/, { en: 'Skill “$1” created' }],
    [/^Навык «(.+)» удалён$/, { en: 'Skill “$1” moved to archive' }],
    [/^Навык «(.+)» импортирован в папку Theta\.$/, { en: 'Skill “$1” imported into Theta.' }],
    [/^Навык «(.+)» импортирован\.$/, { en: 'Skill “$1” imported.' }],
    [/^Мост «(.+)» сохранён$/, { en: 'Bridge “$1” saved' }],
    [/^Мост «(.+)» создан$/, { en: 'Bridge “$1” created' }],
    [/^Мост «(.+)» удалён$/, { en: 'Bridge “$1” deleted' }],
    [/^Папка навыков добавлена\.$/, { en: 'Skill folder added.' }],
    [/^Папка навыков убрана из списка$/, { en: 'Skill folder removed from the list' }],
    [/^Список навыков обновлён$/, { en: 'Skill list refreshed' }],
    [/^Мост ответил за (\d+) мс: ([\s\S]*)$/, { en: 'Bridge replied in $1 ms: $2' }],
    [/^Мост вернул пустой ответ\.$/, { en: 'Bridge returned an empty reply.' }],
    [/^Навык не найден\.$/, { en: 'Skill not found.' }],
    [/^Мост не найден\.$/, { en: 'Bridge not found.' }],
    [/^Спросите что угодно о проекте «(.+)» — Theta изучит код, внесёт правки и проверит результат\.$/, {
      en: 'Ask anything about the «$1» project — Theta will study the code, make edits and verify the result.',
      es: 'Pregunta lo que quieras sobre el proyecto «$1» — Theta estudiará el código, hará cambios y comprobará el resultado.',
      de: 'Fragen Sie alles über das Projekt „$1“ — Theta prüft den Code, nimmt Änderungen vor und überprüft das Ergebnis.',
      fr: 'Posez n’importe quelle question sur le projet « $1 » — Theta étudiera le code, apportera des modifications et vérifiera le résultat.',
      pt: 'Pergunte o que quiser sobre o projeto «$1» — a Theta vai estudar o código, fazer alterações e verificar o resultado.',
      it: 'Chiedi qualsiasi cosa sul progetto «$1» — Theta studierà il codice, apporterà modifiche e verificherà il risultato.',
      zh: '关于项目「$1」，想问什么都可以 — Theta 会研究代码、进行修改并验证结果。',
      ja: '「$1」プロジェクトについて何でも聞いてください — Theta がコードを調べ、編集し、結果を確認します。',
      ko: '«$1» 프로젝트에 대해 무엇이든 물어보세요 — Theta가 코드를 살펴보고 수정한 뒤 결과를 확인합니다.',
      tr: '«$1» projesi hakkında istediğinizi sorun — Theta kodu inceleyecek, düzenleyecek ve sonucu doğrulayacaktır.',
      uk: 'Запитайте що завгодно про проєкт «$1» — Theta вивчить код, внесе правки та перевірить результат.',
      pl: 'Zapytaj o cokolwiek dotyczącego projektu „$1” — Theta przeanalizuje kod, wprowadzi zmiany i zweryfikuje wynik.'
    }],
    [/^«(.+)» и вся история сообщений будут удалены без возможности восстановления\.$/, {
      en: '“$1” and all message history will be permanently deleted.',
      es: '«$1» y todo el historial de mensajes se eliminarán sin posibilidad de recuperación.',
      de: '„$1“ und der gesamte Nachrichtenverlauf werden unwiderruflich gelöscht.',
      fr: '« $1 » et tout l’historique des messages seront supprimés définitivement.',
      pt: '«$1» e todo o histórico de mensagens serão excluídos sem possibilidade de recuperação.',
      it: '«$1» e tutta la cronologia dei messaggi verranno eliminati senza possibilità di recupero.',
      zh: '「$1」及其全部消息记录将被永久删除。',
      ja: '「$1」とすべてのメッセージ履歴は完全に削除され、復元できません。',
      ko: '«$1» 및 모든 메시지 기록이 영구적으로 삭제됩니다.',
      tr: '«$1» ve tüm mesaj geçmişi kalıcı olarak silinecek.',
      uk: '«$1» та вся історія повідомлень будуть видалені без можливості відновлення.',
      pl: '„$1” i cała historia wiadomości zostaną trwale usunięte.'
    }],
    [/^(\d+) мин назад$/, {
      en: '$1 min ago', es: 'hace $1 min', de: 'vor $1 Min.', fr: 'il y a $1 min', pt: 'há $1 min',
      it: '$1 min fa', zh: '$1 分钟前', ja: '$1 分前', ko: '$1분 전', tr: '$1 dk önce',
      uk: '$1 хв тому', pl: '$1 min temu'
    }],
    [/^(\d+) ч назад$/, {
      en: '$1 h ago', es: 'hace $1 h', de: 'vor $1 Std.', fr: 'il y a $1 h', pt: 'há $1 h',
      it: '$1 h fa', zh: '$1 小时前', ja: '$1 時間前', ko: '$1시간 전', tr: '$1 sa önce',
      uk: '$1 год тому', pl: '$1 godz. temu'
    }],
    [/^(\d+) мин (\d+) с$/, {
      en: '$1m $2s', es: '$1 min $2 s', de: '$1 Min. $2 Sek.', fr: '$1 min $2 s', pt: '$1 min $2 s',
      it: '$1 min $2 s', zh: '$1 分 $2 秒', ja: '$1 分 $2 秒', ko: '$1분 $2초', tr: '$1 dk $2 sn',
      uk: '$1 хв $2 с', pl: '$1 min $2 s'
    }],
    [/^(\d+) мс$/, {
      en: '$1 ms', es: '$1 ms', de: '$1 ms', fr: '$1 ms', pt: '$1 ms', it: '$1 ms',
      zh: '$1 毫秒', ja: '$1 ms', ko: '$1ms', tr: '$1 ms', uk: '$1 мс', pl: '$1 ms'
    }],
    [/^(\d+) с$/, {
      en: '$1 s', es: '$1 s', de: '$1 s', fr: '$1 s', pt: '$1 s', it: '$1 s',
      zh: '$1 秒', ja: '$1 秒', ko: '$1초', tr: '$1 sn', uk: '$1 с', pl: '$1 s'
    }],
  ];

  function dynamicTranslate(source, lang) {
    if (lang === 'ru') return null;
    var key = normalizeSpace(source);
    for (var i = 0; i < PATTERNS.length; i++) {
      var m = PATTERNS[i][0].exec(key);
      if (m) {
        var tpl = PATTERNS[i][1][lang] || PATTERNS[i][1].en;
        if (!tpl) return null;
        var out = tpl;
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

  var SKIP_ELEMENT_SELECTOR = 'script,style,noscript,template,[data-no-i18n],.theta-toast,.cm-editor,.markdown,.assistant-content,.user-text,.tool-result,.tool-card-result,.reasoning-content,.session-item-title,.session-item-workspace,.session-rename-input,.chat-messages,.chat-header-title,.message-content,.msg-content,.theta-skill-archive,.theta-skill-toolbar';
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
    if (el && el.closest && el.closest('.assistant-content,.user-text,.tool-result,.tool-card-result,.reasoning-content,.markdown,.session-item-title,.session-item-workspace,.session-rename-input,.chat-header-title,.cm-editor')) return true;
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
    // Apply immediately, without waiting for the backend round-trip.
    runTranslation();
    refreshEnhancedLabels();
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
  // Projects, session avatars, compact UI, portable storage
  // ---------------------------------------------------------------------

  var PROJECT_COLORS = ['#f97316', '#eab308', '#22c55e', '#14b8a6', '#3b82f6', '#8b5cf6', '#ec4899', '#64748b'];
  var AVATAR_COLORS = [
    ['#f97316', '#c2410c'], ['#eab308', '#a16207'], ['#22c55e', '#15803d'], ['#14b8a6', '#0f766e'],
    ['#3b82f6', '#1d4ed8'], ['#8b5cf6', '#6d28d9'], ['#ec4899', '#be185d'], ['#64748b', '#475569']
  ];
  var projectModalKey = null;

  function baseName(p) {
    var e = String(p == null ? '' : p).replace(/[\\/]+$/, '');
    var n = e.split(/[\\/]/);
    return n[n.length - 1] || e;
  }

  function pathKey(p) {
    var v = String(p == null ? '' : p).trim().replace(/\\/g, '/').replace(/\/+$/, '');
    if (/Win/i.test((typeof navigator !== 'undefined' && navigator.platform) || '')) v = v.toLowerCase();
    return v;
  }

  function hashStr(str) {
    var h = 2166136261;
    for (var i = 0; i < str.length; i++) {
      h ^= str.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    return Math.abs(h);
  }

  function shadeHex(hex, factor) {
    var c = String(hex || '').trim();
    if (!/^#[0-9a-fA-F]{6}$/.test(c)) return '#475569';
    var r = Math.round(parseInt(c.slice(1, 3), 16) * factor);
    var g = Math.round(parseInt(c.slice(3, 5), 16) * factor);
    var b = Math.round(parseInt(c.slice(5, 7), 16) * factor);
    function h2(n) { return Math.max(0, Math.min(255, n)).toString(16).padStart(2, '0'); }
    return '#' + h2(r) + h2(g) + h2(b);
  }

  function findProject(path) {
    var key = pathKey(path);
    if (!key) return null;
    for (var i = 0; i < projectList.length; i++) {
      if (pathKey(projectList[i] && projectList[i].path) === key) return projectList[i];
    }
    return null;
  }

  window.__thetaProject = function (path) {
    var p = findProject(path);
    return p && p.name ? { name: p.name } : null;
  };

  function currentWorkspacePath() {
    var pill = document.querySelector('.workspace-pill');
    var p = pill ? (pill.getAttribute('title') || '') : '';
    if (!p) return '';
    var key = pathKey(p);
    if (!key || key === pathKey('Выбрать папку проекта') || key === pathKey('Select project folder')) return '';
    return p;
  }

  function projectVisual(path) {
    var proj = findProject(path);
    var fallback = baseName(path) || '?';
    var label = proj && proj.name ? proj.name : fallback;
    var colors = proj && proj.color
      ? [proj.color, shadeHex(proj.color, 0.72)]
      : AVATAR_COLORS[hashStr(pathKey(path) || label) % AVATAR_COLORS.length];
    return {
      name: label,
      icon: proj && proj.icon ? proj.icon : '',
      color: proj && proj.color ? proj.color : '',
      bg: colors[0],
      bg2: colors[1],
      letter: (label.trim().charAt(0) || '?').toUpperCase(),
      project: proj,
    };
  }

  function setProjects(list) {
    projectList = Array.isArray(list) ? list.slice() : [];
    applyProjectDecorations();
  }

  function decorateTile(el, proj, path, cls) {
    var show = !!(proj && (proj.icon || proj.color));
    var tile = el.querySelector('.' + cls);
    if (!show) {
      if (tile) tile.remove();
      el.classList.remove('has-mini');
      return;
    }
    if (!tile) {
      tile = document.createElement('span');
      tile.className = cls + ' theta-enhance-wrap';
      el.insertBefore(tile, el.firstChild);
    }
    var sig = (proj.icon || '') + '|' + (proj.color || '') + '|' + (proj.name || baseName(path));
    if (tile.dataset.sig !== sig) {
      tile.dataset.sig = sig;
      tile.innerHTML = '';
      if (proj.icon) {
        var img = document.createElement('img');
        img.src = proj.icon;
        img.alt = '';
        tile.appendChild(img);
      } else {
        tile.textContent = ((proj.name || baseName(path)).trim().charAt(0) || '?').toUpperCase();
      }
    }
    if (proj.color) tile.style.background = 'linear-gradient(135deg,' + proj.color + ',' + shadeHex(proj.color, 0.72) + ')';
    else tile.style.background = '';
    el.classList.add('has-mini');
  }

  function decorateWorkspacePill() {
    var pill = document.querySelector('.workspace-pill');
    if (!pill) return;
    var path = pill.getAttribute('title') || '';
    var proj = findProject(path);
    var nameEl = pill.querySelector('.workspace-pill-name');
    if (proj && proj.name) {
      if (nameEl && nameEl.textContent !== proj.name) nameEl.textContent = proj.name;
      pill.dataset.thetaProjName = '1';
    } else if (pill.dataset.thetaProjName === '1') {
      if (nameEl && path) nameEl.textContent = baseName(path);
      delete pill.dataset.thetaProjName;
    }
    decorateTile(pill, proj, path, 'theta-proj-icon');
  }

  function decorateWorkspaceMenu() {
    var menu = document.querySelector('.workspace-menu');
    if (!menu) return;
    var current = menu.querySelector('.workspace-menu-current');
    var pill = document.querySelector('.workspace-pill');
    var curPath = (pill && pill.getAttribute('title')) || currentWorkspacePath();
    if (current) {
      var curSpan = current.querySelector('span');
      var curProj = findProject(curPath);
      if (curSpan) {
        if (curProj && curProj.name) {
          if (curSpan.textContent !== curProj.name) curSpan.textContent = curProj.name;
          current.dataset.thetaProjName = '1';
        } else if (current.dataset.thetaProjName === '1' && curPath) {
          curSpan.textContent = curPath;
          delete current.dataset.thetaProjName;
        }
      }
      decorateTile(current, curProj, curPath, 'theta-mini-icon');
      if (curPath) current.title = curPath;
    }
    var items = menu.querySelectorAll('.workspace-menu-item');
    for (var i = 0; i < items.length; i++) {
      var item = items[i];
      var path = item.getAttribute('title') || '';
      var proj = findProject(path);
      var strong = item.querySelector('.workspace-menu-item-text strong');
      if (strong) {
        if (proj && proj.name) {
          if (strong.textContent !== proj.name) strong.textContent = proj.name;
          strong.dataset.thetaProjName = '1';
        } else if (strong.dataset.thetaProjName === '1') {
          strong.textContent = baseName(path);
          delete strong.dataset.thetaProjName;
        }
      }
      decorateTile(item, proj, path, 'theta-mini-icon');
    }
    if (!menu.querySelector('.theta-project-settings-action')) {
      var btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'workspace-menu-action theta-project-settings-action theta-enhance-wrap';
      btn.setAttribute('data-testid', 'project-settings');
      btn.setAttribute('data-no-i18n', '');
      btn.innerHTML = '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"></circle><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"></path></svg><span></span>';
      btn.querySelector('span').textContent = t('Настройки проекта');
      btn.addEventListener('click', function (ev) {
        ev.preventDefault();
        ev.stopPropagation();
        try { document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })); } catch (e) {}
        setTimeout(openProjectModal, 0);
      });
      var actions = menu.querySelectorAll('.workspace-menu-action');
      var lastAction = actions.length ? actions[actions.length - 1] : null;
      if (lastAction && lastAction.parentNode === menu) menu.insertBefore(btn, lastAction);
      else menu.appendChild(btn);
    }
  }

  function decorateSessions() {
    var items = document.querySelectorAll('.session-item[data-workspace]');
    for (var i = 0; i < items.length; i++) {
      var item = items[i];
      var path = item.getAttribute('data-workspace') || '';
      if (!path) continue;
      var vis = projectVisual(path);
      var hasProjectStyle = !!(vis.project && (vis.project.icon || vis.project.color || vis.project.name));
      if (!hasProjectStyle) {
        var stitle = item.getAttribute('data-session-title') || (item.querySelector('.session-item-title') || {}).textContent || '';
        var seed = item.getAttribute('data-session-id') || stitle || path;
        var ac = AVATAR_COLORS[hashStr(seed) % AVATAR_COLORS.length];
        vis.bg = ac[0];
        vis.bg2 = ac[1];
        vis.letter = (stitle.trim().charAt(0) || vis.letter).toUpperCase();
      }
      var running = item.classList.contains('running');
      item.classList.add('has-avatar');
      var av = item.querySelector('.theta-session-avatar');
      if (!av) {
        av = document.createElement('span');
        av.className = 'theta-session-avatar theta-enhance-wrap';
        av.setAttribute('aria-hidden', 'true');
        item.insertBefore(av, item.firstChild);
      }
      var sig = vis.name + '|' + vis.letter + '|' + vis.icon + '|' + vis.bg + '|' + vis.bg2 + '|' + (running ? '1' : '0');
      if (av.dataset.sig !== sig) {
        av.dataset.sig = sig;
        av.innerHTML = '';
        if (vis.icon) {
          var img = document.createElement('img');
          img.src = vis.icon;
          img.alt = '';
          av.appendChild(img);
        } else {
          av.textContent = vis.letter;
        }
        av.style.background = 'linear-gradient(135deg,' + vis.bg + ',' + vis.bg2 + ')';
        av.classList.toggle('running', running);
      }
      var ws = item.querySelector('.session-item-workspace');
      if (ws) {
        if (vis.project && vis.project.name) {
          if (ws.textContent !== vis.project.name) ws.textContent = vis.project.name;
          ws.dataset.thetaCustomName = '1';
        } else if (ws.dataset.thetaCustomName === '1') {
          ws.textContent = baseName(path);
          delete ws.dataset.thetaCustomName;
        }
      }
    }
  }

  function updateWelcomeSubtitle() {
    var sub = document.querySelector('.welcome-subtitle');
    if (!sub) return;
    var ws = currentWorkspacePath();
    if (!ws) return;
    var proj = findProject(ws);
    var desired = proj && proj.name ? proj.name : '';
    if (sub.getAttribute('data-theta-proj') === desired && sub.getAttribute('data-theta-proj-set') === '1') return;
    if (!desired) {
      if (sub.getAttribute('data-theta-proj-set') !== '1') return;
      sub.removeAttribute('data-theta-proj');
      sub.removeAttribute('data-theta-proj-set');
      sub.textContent = 'Спросите что угодно о проекте «' + baseName(ws) + '» — Theta изучит код, внесёт правки и проверит результат.';
    } else {
      sub.setAttribute('data-theta-proj', desired);
      sub.setAttribute('data-theta-proj-set', '1');
      sub.textContent = 'Спросите что угодно о проекте «' + desired + '» — Theta изучит код, внесёт правки и проверит результат.';
    }
    scheduleTranslation();
  }

  function applyProjectDecorations() {
    decorateWorkspacePill();
    decorateWorkspaceMenu();
    decorateSessions();
    updateWelcomeSubtitle();
  }

  function closeProjectModal() {
    var overlay = document.querySelector('.theta-proj-overlay');
    if (overlay) overlay.remove();
    if (projectModalKey) {
      document.removeEventListener('keydown', projectModalKey, true);
      projectModalKey = null;
    }
  }

  function refreshModalLabels(overlay, ws) {
    function set(k, text) {
      var el = overlay.querySelector('[data-k="' + k + '"]');
      if (el) el.textContent = text;
    }
    var title = overlay.querySelector('.theta-proj-title');
    if (title) title.textContent = t('Настройки проекта');
    set('projectName', t('Название проекта'));
    set('icon', t('Иконка'));
    set('color', t('Цвет'));
    var pick = overlay.querySelector('.theta-proj-pick');
    if (pick) pick.textContent = t('Выбрать файл');
    var clear = overlay.querySelector('.theta-proj-clear');
    if (clear) clear.textContent = t('Убрать');
    var save = overlay.querySelector('.theta-proj-save');
    if (save) save.textContent = t('Сохранить');
    var cancel = overlay.querySelector('.theta-proj-cancel');
    if (cancel) cancel.textContent = t('Отмена');
    var remove = overlay.querySelector('.theta-proj-remove');
    if (remove) remove.textContent = t('Удалить настройки проекта');
    var x = overlay.querySelector('.theta-proj-x');
    if (x) x.title = t('Закрыть');
    var nameInput = overlay.querySelector('.theta-proj-name');
    if (nameInput) nameInput.placeholder = baseName(ws);
  }

  function openProjectModal() {
    var ws = currentWorkspacePath();
    if (!ws) {
      showToast(t('Сначала откройте папку проекта'), true);
      return;
    }
    closeProjectModal();
    var existing = findProject(ws);
    var state = {
      name: existing && existing.name ? existing.name : '',
      color: existing && existing.color ? existing.color : '',
      icon: existing && existing.icon ? existing.icon : '',
    };
    var palette = PROJECT_COLORS.slice();
    var overlay = document.createElement('div');
    overlay.className = 'theta-proj-overlay theta-enhance-wrap';
    overlay.setAttribute('data-no-i18n', '');
    overlay.innerHTML =
      '<div class="theta-proj-modal" role="dialog" aria-modal="true">' +
      '<div class="theta-proj-head"><div class="theta-proj-title"></div><button type="button" class="theta-pane-close theta-proj-x" aria-label="Close">×</button></div>' +
      '<label class="theta-proj-field"><span class="theta-proj-label" data-k="projectName"></span><input type="text" class="theta-input theta-proj-name" maxlength="60" autocomplete="off" spellcheck="false" /></label>' +
      '<div class="theta-proj-grid">' +
      '<div class="theta-proj-field"><span class="theta-proj-label" data-k="icon"></span><div class="theta-proj-upload"><div class="theta-proj-preview"></div><div class="theta-proj-upload-actions"><button type="button" class="btn btn-secondary btn-sm theta-proj-pick"></button><button type="button" class="btn btn-ghost btn-sm theta-proj-clear"></button></div></div><input type="file" accept="image/png,image/jpeg,image/webp,image/gif" hidden /></div>' +
      '<div class="theta-proj-field"><span class="theta-proj-label" data-k="color"></span><div class="theta-proj-colors"></div></div>' +
      '</div>' +
      '<div class="theta-proj-actions"><button type="button" class="btn btn-ghost btn-sm btn-danger-ghost theta-proj-remove"></button><span class="theta-proj-spacer"></span><button type="button" class="btn btn-ghost btn-sm theta-proj-cancel"></button><button type="button" class="btn btn-primary btn-sm theta-proj-save"></button></div>' +
      '</div>';
    (document.querySelector('.app') || document.body).appendChild(overlay);
    overlay.__refreshLabels = function () { refreshModalLabels(overlay, ws); };
    var nameInput = overlay.querySelector('.theta-proj-name');
    var preview = overlay.querySelector('.theta-proj-preview');
    var colorsEl = overlay.querySelector('.theta-proj-colors');
    var clearBtn = overlay.querySelector('.theta-proj-clear');
    var saveBtn = overlay.querySelector('.theta-proj-save');
    var removeBtn = overlay.querySelector('.theta-proj-remove');
    var fileInput = overlay.querySelector('input[type="file"]');
    nameInput.value = state.name;
    removeBtn.style.display = existing ? '' : 'none';

    function renderPreview() {
      var label = nameInput.value.trim() || baseName(ws);
      var letter = (label.trim().charAt(0) || 'Θ').toUpperCase();
      var bg = state.color || '#64748b';
      preview.style.background = 'linear-gradient(135deg,' + bg + ',' + shadeHex(bg, 0.72) + ')';
      preview.innerHTML = '';
      if (state.icon) {
        var img = document.createElement('img');
        img.src = state.icon;
        img.alt = '';
        preview.appendChild(img);
      } else {
        preview.textContent = letter;
      }
      clearBtn.style.visibility = state.icon ? 'visible' : 'hidden';
    }

    function renderColors() {
      colorsEl.innerHTML = '';
      for (var i = 0; i < palette.length; i++) {
        (function (c) {
          var b = document.createElement('button');
          b.type = 'button';
          b.className = 'theta-proj-swatch' + (state.color === c ? ' active' : '');
          b.style.background = c;
          b.title = c;
          b.setAttribute('aria-label', c);
          b.addEventListener('click', function () {
            state.color = state.color === c ? '' : c;
            renderColors();
            renderPreview();
          });
          colorsEl.appendChild(b);
        })(palette[i]);
      }
    }

    function saveProject(remove) {
      var name = remove ? '' : nameInput.value.trim().slice(0, 60);
      var entry = { path: ws, name: name, color: remove ? '' : state.color, icon: remove ? '' : state.icon };
      var next = (projectList || []).filter(function (p) { return pathKey(p && p.path) !== pathKey(ws); });
      if (entry.name || entry.color || entry.icon) next.push(entry);
      saveBtn.disabled = true;
      if (window.theta && window.theta.settings && window.theta.settings.update) {
        window.theta.settings.update({ projects: next }).then(function (updated) {
          if (updated) settingsCache = updated;
          setProjects(updated && updated.projects ? updated.projects : next);
          closeProjectModal();
          scheduleTranslation();
          showToast(t(remove ? 'Настройки проекта удалены' : 'Настройки проекта сохранены'), false);
        }).catch(function (err) {
          saveBtn.disabled = false;
          showToast(errorText(err), true);
        });
      } else {
        saveBtn.disabled = false;
      }
    }

    nameInput.addEventListener('input', renderPreview);
    overlay.querySelector('.theta-proj-pick').addEventListener('click', function () { fileInput.click(); });
    clearBtn.addEventListener('click', function () { state.icon = ''; renderPreview(); });
    fileInput.addEventListener('change', function () {
      var f = fileInput.files && fileInput.files[0];
      if (!f) return;
      if (!/^image\/(png|jpeg|webp|gif)$/i.test(f.type)) {
        showToast(t('Поддерживаются PNG, JPEG, WebP или GIF'), true);
        return;
      }
      if (f.size > 160 * 1024) {
        showToast(t('Файл слишком большой (максимум 160 КБ)'), true);
        return;
      }
      var fr = new FileReader();
      fr.onload = function () { state.icon = String(fr.result || ''); renderPreview(); };
      fr.onerror = function () { showToast(t('Не удалось прочитать файл'), true); };
      fr.readAsDataURL(f);
    });
    saveBtn.addEventListener('click', function () { saveProject(false); });
    removeBtn.addEventListener('click', function () { saveProject(true); });
    overlay.querySelector('.theta-proj-cancel').addEventListener('click', closeProjectModal);
    overlay.querySelector('.theta-proj-x').addEventListener('click', closeProjectModal);
    overlay.addEventListener('mousedown', function (ev) { if (ev.target === overlay) closeProjectModal(); });
    projectModalKey = function (ev) { if (ev.key === 'Escape') { ev.preventDefault(); closeProjectModal(); } };
    document.addEventListener('keydown', projectModalKey, true);
    refreshModalLabels(overlay, ws);
    renderColors();
    renderPreview();
  }

  function isPortableDataDir(dir) {
    return /(^|[\\/])Theta-data([\\/]|$)/.test(String(dir || ''));
  }

  function enhanceDataTab() {
    var pane = document.querySelector('.settings-screen .pane-scroll');
    if (!pane) return;
    if (!appInfoCache && window.theta && window.theta.app && window.theta.app.info) {
      window.theta.app.info().then(function (info) {
        appInfoCache = info || {};
        updateCustomUiLabels();
      }).catch(function () {});
    }
    var boxes = pane.querySelectorAll('.data-box');
    if (boxes.length < 2) return;
    var box = boxes[1];
    var wrap = box.querySelector('.theta-portable-wrap');
    if (!wrap) {
      wrap = document.createElement('div');
      wrap.className = 'theta-portable-wrap theta-enhance-wrap';
      wrap.setAttribute('data-no-i18n', '');
      wrap.innerHTML =
        '<div class="data-row theta-portable-row">' +
        '<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12a9 9 0 0 1-9 9m9-9a9 9 0 0 0-9-9m9 9H3m9 9a9 9 0 0 1-9-9m9 9c1.66 0 3-4.03 3-9s-1.34-9-3-9m0 18c-1.66 0-3-4.03-3-9s1.34-9 3-9"></path></svg>' +
        '<div class="data-row-text"><strong></strong><span></span></div>' +
        '<button type="button" class="btn btn-secondary btn-sm theta-portable-btn" data-testid="enable-portable"></button>' +
        '</div>' +
        '<div class="theta-portable-msg" hidden></div>';
      var firstRow = box.querySelector('.data-row');
      if (firstRow && firstRow.parentNode === box) box.insertBefore(wrap, firstRow.nextSibling);
      else box.appendChild(wrap);
      wrap.querySelector('.theta-portable-btn').addEventListener('click', function () {
        var btn = wrap.querySelector('.theta-portable-btn');
        if (portableBusy) return;
        if (portablePending) {
          if (window.theta && window.theta.app && window.theta.app.restart) window.theta.app.restart().catch(function () {});
          return;
        }
        if (isPortableDataDir(appInfoCache && appInfoCache.dataDir)) {
          if (window.theta && window.theta.app && window.theta.app.openDataDir) window.theta.app.openDataDir().catch(function () {});
          return;
        }
        if (!window.theta || !window.theta.app || !window.theta.app.enablePortableData) return;
        portableBusy = true;
        btn.disabled = true;
        window.theta.app.enablePortableData().then(function (res) {
          portableBusy = false;
          portablePending = res || { ok: true };
          updateCustomUiLabels();
        }).catch(function (err) {
          portableBusy = false;
          updateCustomUiLabels();
          showToast(errorText(err), true);
        });
      });
    }
    updateCustomUiLabels();
  }

  function enhanceSettingsText() {
    var screen = document.querySelector('.settings-screen');
    if (!screen) return;
    var active = screen.querySelector('.settings-nav-item.active');
    var tab = active ? (active.getAttribute('data-testid') || '').replace('settings-tab-', '') : '';
    var pane = screen.querySelector('.settings-pane');
    if (pane && tab && pane.getAttribute('data-theta-tab') !== tab) pane.setAttribute('data-theta-tab', tab);
    if (pane && tab === 'skills') {
      var sub = pane.querySelector('.pane-head p');
      var text = currentLang === 'ru' ? 'Настоящие Agent Skills' : t('Real Agent Skills');
      if (sub && sub.textContent !== text) sub.textContent = text;
    }
  }

  function updateCustomUiLabels() {
    var projectBtn = document.querySelector('.theta-project-settings-action span');
    if (projectBtn) projectBtn.textContent = t('Настройки проекта');
    var modal = document.querySelector('.theta-proj-overlay');
    if (modal && typeof modal.__refreshLabels === 'function') modal.__refreshLabels();

    var wrap = document.querySelector('.theta-portable-wrap');
    if (wrap) {
      var dataDir = (appInfoCache && appInfoCache.dataDir) || '';
      var portable = isPortableDataDir(dataDir) || !!portablePending;
      var strong = wrap.querySelector('.data-row-text strong');
      var span = wrap.querySelector('.data-row-text span');
      var btn = wrap.querySelector('.theta-portable-btn');
      var msg = wrap.querySelector('.theta-portable-msg');
      if (strong) strong.textContent = t('Переносимый режим');
      if (span) span.textContent = portable
        ? t('Данные хранятся рядом с Theta.exe в папке Theta-data.')
        : t('Храните чаты и настройки рядом с Theta.exe — они переживут переустановку ОС.');
      if (btn) {
        if (portablePending) {
          btn.textContent = t('Перезапустить');
          btn.disabled = false;
        } else if (isPortableDataDir(dataDir)) {
          btn.textContent = t('Открыть папку');
          btn.disabled = false;
        } else {
          btn.textContent = portableBusy ? t('Копирование…') : t('Сделать переносимым');
          btn.disabled = !!portableBusy;
        }
      }
      if (msg) {
        msg.innerHTML = '';
        if (portablePending) {
          msg.hidden = false;
          var line = document.createElement('span');
          line.textContent = t('Данные скопированы в') + ' ' + (portablePending.path || 'Theta-data') + '. ' + t('Перезапустите Theta, чтобы продолжить с новой папкой.');
          msg.appendChild(line);
          var later = document.createElement('button');
          later.type = 'button';
          later.className = 'btn btn-ghost btn-sm';
          later.textContent = t('Позже');
          later.addEventListener('click', function () { portablePending = null; updateCustomUiLabels(); });
          msg.appendChild(later);
        } else {
          msg.hidden = true;
        }
      }
    }
  }

  function injectModernStyles() {
    if (document.getElementById('theta-modern-style')) return;
    var style = document.createElement('style');
    style.id = 'theta-modern-style';
    style.textContent = [
      '.settings-screen .pane-head{margin-bottom:14px}',
      '.settings-screen .pane-head p,.settings-screen p,.settings-screen .field-hint,.settings-screen .settings-hint,.settings-screen .toggle-text small,.settings-screen .about-lead,.settings-screen .about-note,.settings-screen .theta-archive-sub,.settings-screen .skill-card-preview,.settings-screen .bridge-card-text>p,.settings-screen .bridge-help{display:none!important}',
      '.settings-screen .settings-pane[data-theta-tab="skills"] .pane-head p{display:block!important;font-size:12px;color:var(--text-3);margin:2px 0 0}',
      '.settings-screen .settings-note:not(.ok):not(.error){display:none!important}',
      '.settings-screen .settings-note.ok,.settings-screen .settings-note.error{display:block!important;font-size:11.6px;line-height:1.45;padding:7px 9px;border-radius:8px;background:var(--surface-2);margin-top:8px}',
      '.settings-screen .settings-section{margin-bottom:16px}',
      '.settings-screen .settings-section-title{margin-bottom:7px}',
      '.settings-screen .skill-meta .skill-path{display:none}',
      '.settings-screen .skill-card-desc{display:-webkit-box!important;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;font-size:11.6px;line-height:1.4;color:var(--text-2);margin:3px 0 0}',
      '.settings-screen .skill-card{padding:10px 12px}',
      '.settings-screen .skill-card-head{gap:9px}',
      '.settings-screen .provider-card p,.settings-screen .mcp-card p{display:none!important}',
      '.settings-screen .data-row{padding:9px 12px}',
      '.settings-screen .data-row-text span{display:none!important}',
      '.sidebar-top{padding:10px 10px 6px}',
      '.new-session-btn{height:36px;border-radius:10px;border:1px solid var(--border);background:var(--surface);font-weight:560;box-shadow:0 1px 2px rgba(0,0,0,.04)}',
      '.new-session-btn:hover{border-color:var(--border-strong);background:var(--surface-2)}',
      '.sidebar-search{margin-top:8px}',
      '.session-group-label{font-size:10px;letter-spacing:.08em;text-transform:uppercase;font-weight:650;color:var(--text-3);padding:10px 12px 4px}',
      '.session-list{display:flex;flex-direction:column;gap:3px;padding:0 6px}',
      '.session-item{padding:8px;border-radius:11px;gap:9px;border:1px solid transparent;transition:background .12s,border-color .12s}',
      '.session-item:hover{background:var(--surface);border-color:var(--border)}',
      '.session-item.active{background:var(--surface);border-color:var(--border-strong);box-shadow:0 1px 2px rgba(0,0,0,.04)}',
      '.session-item.active:before{display:none}',
      '.session-item.has-avatar .session-glyph{display:none!important}',
      '.session-item.has-avatar{padding-left:8px}',
      '.theta-session-avatar{width:30px;height:30px;flex:0 0 30px;border-radius:9px;display:grid;place-items:center;font-size:12px;font-weight:650;color:#fff;overflow:hidden;position:relative;box-shadow:inset 0 0 0 1px rgba(255,255,255,.16)}',
      '.theta-session-avatar img{width:100%;height:100%;object-fit:cover;display:block}',
      '.theta-session-avatar.running::after{content:"";position:absolute;inset:-2px;border-radius:11px;border:2px solid var(--accent);border-top-color:transparent;animation:theta-spin .8s linear infinite}',
      '@keyframes theta-spin{to{transform:rotate(360deg)}}',
      '.session-item-title{font-size:12.7px;font-weight:560;line-height:1.3}',
      '.session-item-sub{font-size:10.6px;margin-top:2px}',
      '.session-item-actions{gap:1px}',
      '.theta-proj-icon{width:22px;height:22px;flex:0 0 22px;border-radius:7px;display:grid;place-items:center;overflow:hidden;color:#fff;font-size:11px;font-weight:700;background:var(--surface-2)}',
      '.theta-proj-icon img,.theta-mini-icon img{width:100%;height:100%;object-fit:cover;display:block}',
      '.workspace-pill.has-proj-tile>svg:first-of-type{display:none}',
      '.workspace-pill.has-proj-tile{padding-left:5px}',
      '.theta-mini-icon{width:24px;height:24px;flex:0 0 24px;border-radius:7px;display:grid;place-items:center;overflow:hidden;color:#fff;font-size:11px;font-weight:700;background:var(--surface-2)}',
      '.workspace-menu-item.has-mini>svg:first-of-type,.workspace-menu-current.has-mini>svg:first-of-type{display:none}',
      '.workspace-menu-item-text{min-width:0}',
      '.theta-proj-overlay{position:fixed;inset:0;z-index:100000;display:grid;place-items:center;background:rgba(0,0,0,.35);padding:24px}',
      '.theta-proj-modal{width:min(520px,100%);background:var(--surface);color:var(--text);border:1px solid var(--border);border-radius:16px;box-shadow:0 24px 70px rgba(0,0,0,.28);padding:16px 18px 14px;font-family:var(--font-ui)}',
      '.theta-proj-head{display:flex;align-items:center;justify-content:space-between;margin-bottom:12px}',
      '.theta-proj-title{font-size:15px;font-weight:650}',
      '.theta-proj-field{display:flex;flex-direction:column;gap:6px;margin-bottom:12px}',
      '.theta-proj-label{font-size:11.5px;font-weight:600;color:var(--text-2)}',
      '.theta-input{height:36px;border-radius:9px;border:1px solid var(--border);background:var(--surface);color:var(--text);padding:0 10px;font-size:13px;font-family:var(--font-ui);outline:none}',
      '.theta-input:focus{border-color:var(--border-strong)}',
      '.theta-proj-grid{display:grid;grid-template-columns:1fr 1fr;gap:14px}',
      '.theta-proj-upload{display:flex;align-items:center;gap:10px}',
      '.theta-proj-preview{width:56px;height:56px;flex:0 0 56px;border-radius:14px;display:grid;place-items:center;overflow:hidden;color:#fff;font-size:22px;font-weight:700;box-shadow:inset 0 0 0 1px rgba(255,255,255,.18)}',
      '.theta-proj-preview img{width:100%;height:100%;object-fit:cover;display:block}',
      '.theta-proj-upload-actions{display:flex;flex-direction:column;gap:5px;align-items:flex-start}',
      '.theta-proj-colors{display:flex;flex-wrap:wrap;gap:8px;align-items:center;min-height:36px}',
      '.theta-proj-swatch{width:22px;height:22px;border-radius:7px;border:2px solid transparent;cursor:pointer;padding:0;outline:none}',
      '.theta-proj-swatch.active{border-color:var(--text);box-shadow:0 0 0 2px var(--surface) inset}',
      '.theta-proj-actions{display:flex;align-items:center;gap:8px;margin-top:4px}',
      '.theta-proj-spacer{flex:1}',
      '.theta-portable-wrap{border-top:1px solid var(--border)}',
      '.theta-portable-msg{display:flex;align-items:center;gap:8px;padding:8px 12px 10px;font-size:11.6px;color:var(--text-2);line-height:1.4;flex-wrap:wrap}',
      '.theta-portable-msg[hidden]{display:none}',
      '@media (max-width:720px){.theta-proj-grid{grid-template-columns:1fr}}',
    ].join('\n');
    document.head.appendChild(style);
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
        enhanceSettingsText();
        enhanceDataTab();
        decorateWorkspacePill();
        decorateWorkspaceMenu();
        decorateSessions();
      } finally {
        domBusy = false;
      }
    }, typeof delay === 'number' ? delay : 60);
  }

  function refreshEnhancedLabels() {
    updateLanguageSectionLabels();
    enhanceSettingsText();
    updateCustomUiLabels();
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
    injectModernStyles();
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
          if (s && Array.isArray(s.projects)) setProjects(s.projects);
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
