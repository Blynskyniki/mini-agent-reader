// The session opts in. Legacy CDP has its own coordinate registry.
(() => {
  const solve = globalThis.__marSolve,
    epoch = globalThis.__marEpoch;
  const measure = globalThis.__marMeasure;
  delete globalThis.__marSolve;
  let cache,
    version = -1;
  const px = (v) => Math.max(0, Math.min(100000, parseFloat(v) || 0));
  const controls = new Set(['input', 'textarea', 'button', 'select']);
  const ignore = new Set(['script', 'style', 'head', 'option', 'template', 'noscript']);
  const dimension = (v, fallback) => (v && /(?:px|%)$/.test(v) ? v : fallback);
  function columns(v = '') {
    const repeated = /^repeat\((\d+),\s*([^()]+)\)$/.exec(v);
    if (repeated) return Array(Math.min(+repeated[1], 64)).fill(repeated[2]);
    return v.trim().split(/\s+/).filter(Boolean);
  }
  function textOf(el) {
    if (controls.has(el.localName) && el.localName !== 'button') {
      if (el.type === 'password' || /password|one-time-code|cc-/.test(el.getAttribute('autocomplete') || ''))
        return '••••';
      return String(el.value || el.getAttribute('placeholder') || '').slice(0, 128);
    }
    let text = '';
    for (const n of el.childNodes) if (n.nodeType === 3) text += n.textContent;
    return text.trim().replace(/\s+/g, ' ').slice(0, 256);
  }
  function layout() {
    if (cache && version === epoch()) return cache;
    const elements = [],
      specs = [],
      colors = [];
    function walk(el, parent, depth) {
      if (
        !el ||
        depth > 90 ||
        elements.length >= 10000 ||
        ignore.has(el.localName) ||
        el.hidden ||
        el.type === 'hidden'
      )
        return;
      const s = __mar_cascade(el);
      if (s.display === 'none' || s.visibility === 'hidden') return;
      const tag = el.localName;
      const control = controls.has(tag);
      const text = textOf(el);
      const font = px(s['font-size']) || (tag === 'h1' ? 30 : tag === 'h2' ? 24 : 16);
      const height = control ? 34 : text ? Math.ceil(font * 1.5) : tag === 'img' ? 96 : 0;
      const width = control
        ? Math.max(90, Math.min(600, 24 + measure(text, font)))
        : tag === 'body'
          ? innerWidth
          : 0;
      const i = elements.length;
      elements.push(el);
      colors.push([s.color || colors[parent]?.[0] || '#172036', s['background-color'] || s.background || '']);
      specs.push({
        parent,
        display: s.display || 'block',
        column: s['flex-direction'] === 'column',
        wrap: s['flex-wrap'] === 'wrap',
        grow: px(s['flex-grow'] || s.flex),
        width: dimension(s.width, width ? width + 'px' : 'auto'),
        height: dimension(s.height, 'auto'),
        min_height: Math.max(px(s['min-height']), s.height ? 0 : height),
        gap: px(s.gap),
        padding: px(s.padding),
        margin: px(s.margin),
        columns: columns(s['grid-template-columns']),
        align: s['align-items'] || '',
        justify: s['justify-content'] || '',
      });
      for (const child of el.children) walk(child, i, depth + 1);
    }
    walk(document.body, 0, 0);
    const boxes = JSON.parse(solve(JSON.stringify(specs)));
    cache = new Map();
    for (let i = 0; i < boxes.length; i++)
      cache.set(elements[i].marNodeId, { el: elements[i], box: boxes[i], colors: colors[i] });
    version = epoch();
    return cache;
  }
  function rect(el) {
    const [x, y, w, h] = layout().get(el.marNodeId)?.box || [0, 0, 0, 0];
    return new DOMRect(x, y - scrollY, w, h);
  }
  Object.defineProperty(Element.prototype, 'getBoundingClientRect', {
    value: function () {
      return rect(this);
    },
    configurable: true,
  });
  Object.defineProperty(Element.prototype, 'getClientRects', {
    value: function () {
      const r = rect(this);
      return r.width && r.height ? [r] : [];
    },
    configurable: true,
  });
  for (const name of [
    'clientWidth',
    'clientHeight',
    'offsetWidth',
    'offsetHeight',
    'scrollWidth',
    'scrollHeight',
  ]) {
    Object.defineProperty(name.startsWith('offset') ? HTMLElement.prototype : Element.prototype, name, {
      get() {
        return rect(this)[name.endsWith('Width') ? 'width' : 'height'];
      },
      configurable: true,
    });
  }
  Element.prototype.scrollIntoView = function () {
    globalThis.scrollY = globalThis.pageYOffset = Math.max(0, rect(this).top + scrollY);
    document.dispatchEvent(new Event('scroll', { bubbles: true }));
  };
  const observers = new Set();
  class Observer {
    constructor(cb) {
      this.cb = cb;
      this.targets = new Map();
    }
    observe(el) {
      this.targets.set(el, null);
      observers.add(this);
      queueMicrotask(() => this.check());
    }
    unobserve(el) {
      this.targets.delete(el);
      if (!this.targets.size) observers.delete(this);
    }
    disconnect() {
      observers.delete(this);
      this.targets.clear();
    }
    takeRecords() {
      return [];
    }
    check() {
      const entries = [];
      for (const [target, last] of this.targets) {
        const [key, entry] = this.entry(target, rect(target));
        if (key !== last) {
          this.targets.set(target, key);
          entries.push(entry);
        }
      }
      if (entries.length) this.cb(entries, this);
    }
  }
  globalThis.ResizeObserver = class ResizeObserver extends Observer {
    entry(target, r) {
      const size = [{ inlineSize: r.width, blockSize: r.height }];
      return [
        r.width + ':' + r.height,
        { target, contentRect: r, borderBoxSize: size, contentBoxSize: size },
      ];
    }
  };
  globalThis.IntersectionObserver = class IntersectionObserver extends Observer {
    constructor(cb, opts = {}) {
      super(cb);
      this.root = opts.root || null;
      this.rootMargin = opts.rootMargin || '0px';
      this.thresholds = [].concat(opts.threshold || 0);
    }
    entry(target, r) {
      const root = this.root ? rect(this.root) : new DOMRect(0, 0, innerWidth, innerHeight);
      const x = Math.max(root.left, r.left),
        y = Math.max(root.top, r.top);
      const w = Math.max(0, Math.min(root.right, r.right) - x),
        h = Math.max(0, Math.min(root.bottom, r.bottom) - y);
      const ratio = (w * h) / (r.width * r.height || 1);
      const key = this.thresholds.filter((t) => ratio >= t).length + ':' + (ratio > 0);
      return [
        key,
        {
          target,
          isIntersecting: ratio > 0,
          isVisible: ratio > 0,
          intersectionRatio: ratio,
          rootBounds: root,
          intersectionRect: new DOMRect(x, y, w, h),
          boundingClientRect: r,
          time: performance.now(),
        },
      ];
    }
  };
  globalThis.__marObserve = () => {
    for (const observer of observers) observer.check();
  };
  globalThis.__marFrame = () => {
    const nodes = [];
    for (const [
      id,
      {
        el,
        box: [x, top, w, h],
        colors: [fg, bg],
      },
    ] of layout()) {
      const y = top - scrollY;
      if (y + h <= 0 || y >= innerHeight || w <= 0 || h <= 0) continue;
      nodes.push({
        id: 'e' + id,
        x,
        y,
        w,
        h,
        tag: el.localName,
        type: el.getAttribute('type') || '',
        action:
          controls.has(el.localName) ||
          el.localName === 'a' ||
          el.hasAttribute('onclick') ||
          el.hasAttribute('role'),
        text: textOf(el),
        fg,
        bg,
      });
      if (nodes.length >= 1000) break;
    }
    return nodes;
  };
})();
