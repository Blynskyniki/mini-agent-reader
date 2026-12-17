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
    type(el) === 'password' || /password|one-time-code|cc-/.test(el.getAttribute('autocomplete') || '');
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
  function label(el, role) {
    const named =
      el.getAttribute('aria-label') ||
      el.getAttribute('placeholder') ||
      el.getAttribute('alt') ||
      el.getAttribute('title');
    if (named) return compact(named);
    if (input(el)) {
      const wrapped = el.closest('label');
      const linked = el.id
        ? Array.from(document.querySelectorAll('label[for]')).find((n) => n.getAttribute('for') === el.id)
        : null;
      return compact((wrapped || linked)?.textContent || el.getAttribute('name') || el.id || '');
    }
    if (['main', 'navigation', 'region', 'article', 'form', 'table', 'dialog', 'group'].includes(role))
      return '';
    return compact(el.textContent);
  }
  function snapshot() {
    handles.clear();
    const rows = [];
    function visit(el, region, depth) {
      if (
        !el ||
        depth > 128 ||
        rows.length >= 10000 ||
        /^(script|style|template|noscript|head|option)$/.test(el.localName)
      )
        return;
      if (el.hidden || el.getAttribute('aria-hidden') === 'true' || type(el) === 'hidden') return;
      const style = __mar_cascade(el);
      if (style.display === 'none' || style.visibility === 'hidden') return;
      const role = roleOf(el) || (!el.children.length && compact(el.textContent) ? 'text' : '');
      const ref = 'e' + el.marNodeId;
      if (role) {
        const row = { ref, role, name: label(el, role) };
        if (region) row.region = region;
        if (input(el)) row.value = secret(el) ? '••••' : compact(el.value);
        if (el.localName === 'select')
          row.options = Array.from(el.querySelectorAll('option'))
            .slice(0, 12)
            .map((o) => [compact(o.value), compact(o.textContent)]);
        if (['checkbox', 'radio'].includes(role)) row.checked = !!el.checked;
        if (el.disabled) row.disabled = true;
        if (el.getAttribute('aria-expanded') != null) row.expanded = el.getAttribute('aria-expanded');
        if (role === 'link') row.href = String(el.href || '').slice(0, 256);
        handles.set(ref, el);
        rows.push(row);
        if (['main', 'region', 'form', 'navigation', 'article', 'dialog', 'row'].includes(role)) region = ref;
      }
      for (const child of el.children) visit(child, region, depth + 1);
    }
    visit(document.body, null, 0);
    return rows;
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
  Object.defineProperty(globalThis, '__marAgent', { value: Object.freeze({ snapshot, act }) });
})();
