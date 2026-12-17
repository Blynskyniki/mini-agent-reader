// Installed once per document before application scripts. References belong to
// this document only. Never copy a page's markup into the viewer.
(() => {
  const handles = new Map();
  const roles = {
    a: 'link',
    button: 'button',
    textarea: 'textbox',
    select: 'combobox',
    main: 'main',
    nav: 'navigation',
    section: 'region',
    article: 'article',
    form: 'form',
    summary: 'button',
    details: 'group',
    dialog: 'dialog',
    table: 'table',
    tr: 'row',
    p: 'text',
    li: 'item',
    label: 'label',
    img: 'image',
    output: 'status',
  };
  const compact = (text) =>
    String(text ?? '')
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 160);
  const type = (el) => (el.getAttribute('type') || '').toLowerCase();
  const secret = (el) =>
    type(el) === 'password' ||
    /password|one-time-code|cc-/.test((el.getAttribute('autocomplete') || '').toLowerCase());
  const input = (el) => /^(input|textarea|select)$/.test(el.localName);
  function roleOf(el) {
    if (el.localName === 'input')
      return ['', 'email', 'tel', 'text', 'url'].includes(type(el)) ? 'textbox' : type(el);
    if (/^h[1-6]$/.test(el.localName)) return 'heading';
    return (
      el.getAttribute('role') ||
      roles[el.localName] ||
      (el.hasAttribute('onclick') || el.hasAttribute('tabindex') ? 'button' : '')
    );
  }
  const regions = new Set([
    'main',
    'region',
    'form',
    'navigation',
    'article',
    'dialog',
    'row',
    'table',
    'listitem',
  ]);
  const atomic = new Set(['heading', 'button', 'link', 'label', 'status', 'text', 'item']);
  const blocks = new Set([
    'div',
    'p',
    'section',
    'article',
    'ul',
    'ol',
    'table',
    'form',
    'header',
    'footer',
    'main',
    'nav',
    'li',
  ]);
  let labels, collapsed, controls, modal, hasLabelReferences;
  function hidden(el) {
    if (
      el.hidden ||
      el.hasAttribute('inert') ||
      el.getAttribute('aria-hidden') === 'true' ||
      type(el) === 'hidden' ||
      collapsed.has(el.id) ||
      (el.localName === 'dialog' && !el.hasAttribute('open'))
    )
      return true;
    const s = __mar_cascade(el);
    return (
      s.display === 'none' || s.visibility === 'hidden' || s.visibility === 'collapse' || s.opacity === '0'
    );
  }
  function textOf(el, depth = 0) {
    if (depth > 128 || (input(el) && secret(el))) return '';
    let result = '';
    for (const child of el.childNodes) {
      if (child.nodeType === 3) result += child.textContent;
      else if (
        child.nodeType === 1 &&
        !/^(script|style|template|noscript)$/.test(child.localName) &&
        !hidden(child)
      ) {
        const part =
          child.localName === 'br'
            ? ' '
            : child.localName === 'img'
              ? child.getAttribute('alt') || ''
              : textOf(child, depth + 1);
        result += blocks.has(child.localName) ? ' ' + part + ' ' : part;
      }
      if (result.length >= 320) break;
    }
    return result;
  }
  function label(el, role) {
    const ids = el.getAttribute('aria-labelledby');
    const associated =
      ids &&
      ids
        .trim()
        .split(/\s+/)
        .map((id) => document.getElementById(id)?.textContent || '')
        .join(' ');
    const named = associated || el.getAttribute('aria-label');
    if (named) return compact(named);
    if (input(el)) {
      const linked = labels.get(el.id) || el.closest('label');
      return compact(
        (linked && textOf(linked)) || el.getAttribute('placeholder') || el.getAttribute('name') || el.id,
      );
    }
    if (regions.has(role)) return '';
    return compact(el.getAttribute('alt') || textOf(el) || el.getAttribute('title'));
  }
  function formState(el, row) {
    if (input(el)) {
      row.value = secret(el) ? '••••' : compact(el.value);
      if (el.required || el.hasAttribute('required') || el.getAttribute('aria-required') === 'true')
        row.required = true;
      const hint = el.getAttribute('placeholder');
      if (hint && hint !== row.name) row.placeholder = compact(hint);
    }
    if (['checkbox', 'radio'].includes(row.role)) row.checked = !!el.checked;
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') row.disabled = true;
    if (el.hasAttribute('aria-expanded')) row.expanded = el.getAttribute('aria-expanded');
  }
  function snapshot() {
    handles.clear();
    hasLabelReferences = !!document.querySelector('[aria-labelledby]');
    labels = new Map();
    collapsed = new Set();
    controls = new Set();
    modal = null;
    for (const el of document.querySelectorAll('label[for]')) labels.set(el.getAttribute('for'), el);
    for (const el of document.querySelectorAll('[aria-expanded="false"][aria-controls]')) {
      if (hidden(el)) continue;
      for (const id of el.getAttribute('aria-controls').trim().split(/\s+/)) if (id) collapsed.add(id);
    }
    for (const el of document.querySelectorAll(
      'dialog[open],[aria-modal="true"],[role="dialog"],[class*="modal"][aria-hidden="false"]',
    )) {
      let parent = el;
      while (parent && !hidden(parent)) parent = parent.parentElement;
      if (!parent) modal = el;
    }
    const rows = [];
    function visit(el, region, depth, covered = false) {
      if (
        !el ||
        depth > 128 ||
        rows.length >= 10000 ||
        /^(script|style|template|noscript|head|option)$/.test(el.localName) ||
        hidden(el)
      )
        return;
      const children = Array.from(el.children);
      let role = el === modal ? 'dialog' : roleOf(el);
      if (
        !role &&
        !covered &&
        children.every((c) => !blocks.has(c.localName) && !roleOf(c)) &&
        compact(el.textContent)
      )
        role = 'text';
      if (covered && ['text', 'image', 'label'].includes(role)) role = '';
      const ref = 'e' + el.marNodeId;
      if (role) {
        const row = { ref, role, name: label(el, role) };
        if (region) row.region = region;
        formState(el, row);
        if (el.localName === 'select')
          row.options = Array.from(el.querySelectorAll('option'))
            .slice(0, 12)
            .map((o) => [compact(o.value), compact(o.textContent)]);
        if (role === 'link') row.href = String(el.href || '').slice(0, 256);
        if (role === 'link' || role === 'button' || input(el)) controls.add(ref);
        if (role === 'article' || role === 'region' || role === 'form' || role === 'dialog') {
          const heading = el.querySelector('h1,h2,h3,h4,h5,h6,legend');
          if (!row.name && heading && !hidden(heading) && role !== 'region')
            row.name = compact(textOf(heading));
        }
        handles.set(ref, el);
        rows.push(row);
        if (regions.has(role)) region = ref;
      }
      for (const child of children) {
        if (el.localName === 'details' && !el.hasAttribute('open') && child.localName !== 'summary') continue;
        visit(child, region, depth + 1, covered || atomic.has(role));
      }
    }
    visit(modal || document.body, null, 0);
    return rows;
  }
  // An isolated form value or leaf text edit needs only the matching rows.
  // Dependencies such as labelled controls and region headings require a rebuild.
  function edited(ids) {
    const changes = [];
    for (const id of ids) {
      const ref = 'e' + id,
        el = handles.get(ref);
      if (!el || !document.contains(el) || !controls.has(ref) || el.closest('label') || hasLabelReferences)
        return null;
      for (let parent = el.parentElement; parent; parent = parent.parentElement) {
        if (handles.has('e' + parent.marNodeId) && !regions.has(roleOf(parent))) return null;
      }
      const role = roleOf(el),
        row = { ref, role, name: label(el, role) };
      if (role === 'link' || el.localName === 'select') return null;
      formState(el, row);
      changes.push(row);
    }
    return changes;
  }
  function viewport() {
    const refs = [];
    for (const [ref, el] of handles) {
      const r = el.getBoundingClientRect();
      if (
        r.width > 0 &&
        r.height > 0 &&
        r.top < innerHeight &&
        r.bottom > 0 &&
        r.left < innerWidth &&
        r.right > 0
      )
        refs.push(ref);
    }
    return refs;
  }
  function press(el, key) {
    const init = { key, code: key, bubbles: true, cancelable: true };
    if (el.dispatchEvent(new KeyboardEvent('keydown', init))) {
      if (key === 'Enter' && el.localName === 'input') el.closest('form')?.requestSubmit();
      else if (key === 'Enter' && ['a', 'button'].includes(el.localName)) click(el);
      else if (input(el) && (key === 'Backspace' || key.length === 1)) {
        el.value = key === 'Backspace' ? el.value.slice(0, -1) : el.value + key;
        el.dispatchEvent(new Event('input', { bubbles: true }));
      }
    }
    el.dispatchEvent(new KeyboardEvent('keyup', init));
  }
  function click(el) {
    const check = el.localName === 'input' && ['checkbox', 'radio'].includes(type(el));
    const previous = el.checked;
    if (check) el.checked = type(el) === 'radio' || !previous;
    if (!el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }))) {
      if (check) el.checked = previous;
      return;
    }
    if (check) {
      for (const ev of ['input', 'change']) el.dispatchEvent(new Event(ev, { bubbles: true }));
    } else if (el.localName === 'a' && el.getAttribute('href')) {
      const href = el.getAttribute('href');
      if (!href.startsWith('#')) location.href = new URL(href, location.href).href;
      else document.getElementById(href.slice(1))?.scrollIntoView();
    } else if ((el.localName === 'button' && !type(el)) || type(el) === 'submit')
      el.closest('form')?.requestSubmit(el);
  }
  function act(a) {
    const el = a.ref ? handles.get(a.ref) : document.activeElement;
    if (a.ref && (!el || !document.contains(el))) throw Error('STALE_REF');
    if (a.type === 'scroll') {
      const dy = Math.max(-5000, Math.min(5000, Number(a.dy ?? 600)));
      if (!Number.isFinite(dy)) throw Error('invalid scroll distance');
      globalThis.scrollY = globalThis.pageYOffset = Math.max(0, scrollY + dy);
      document.dispatchEvent(new Event('scroll', { bubbles: true }));
      return { scrollY };
    }
    if (!el || (!a.ref && a.type !== 'press')) throw Error('ref required');
    if (modal && el !== modal && !modal.contains(el)) throw Error('element behind modal');
    if (el.disabled || el.getAttribute('aria-disabled') === 'true') throw Error('disabled');
    el.focus?.();
    switch (a.type) {
      case 'click':
        click(el);
        break;
      case 'press':
        if (!a.key) throw Error('key required');
        press(el, String(a.key));
        break;
      case 'type':
      case 'fill':
      case 'select': {
        const value = a.text ?? a.value;
        if (typeof value !== 'string' || !input(el) || el.readOnly)
          throw Error('editable field and text required');
        if (a.type === 'select') {
          const opts = Array.from(el.querySelectorAll('option'));
          if (el.localName !== 'select' || !opts.some((o) => o.value === value && !o.disabled))
            throw Error('option unavailable');
          for (const o of opts) o.toggleAttribute('selected', o.value === value);
        }
        el.value = (a.type === 'type' ? el.value : '') + value;
        for (const ev of ['input', 'change']) el.dispatchEvent(new Event(ev, { bubbles: true }));
        if (a.submit) press(el, 'Enter');
        break;
      }
      default:
        throw Error('unknown action');
    }
    return {};
  }
  Object.defineProperty(globalThis, '__marAgent', {
    value: Object.freeze({ snapshot, act, edited, viewport }),
  });
})();
