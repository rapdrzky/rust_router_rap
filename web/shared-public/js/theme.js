(function () {
  var KEY = 'raprouter_theme';
  var DEFAULT_THEME = 'dark';
  function stored() {
    try {
      var v = localStorage.getItem(KEY);
      return v === 'light' || v === 'dark' ? v : null;
    } catch (e) { return null; }
  }
  function apply(t) {
    var resolved = t || DEFAULT_THEME;
    var root = document.documentElement;
    root.dataset.theme = resolved;
    root.style.colorScheme = resolved;
    var meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute('content', resolved === 'dark' ? meta.dataset.dark : meta.dataset.light);
    window.dispatchEvent(new CustomEvent('rr:theme', { detail: resolved }));
  }
  window.RRTheme = {
    get: function () { return stored() || DEFAULT_THEME; },
    set: function (t) {
      try {
        if (t) localStorage.setItem(KEY, t); else localStorage.removeItem(KEY);
      } catch (e) {}
      apply(t);
    },
    toggle: function () {
      var n = window.RRTheme.get() === 'dark' ? 'light' : 'dark';
      window.RRTheme.set(n);
      return n;
    },
  };
  apply(stored());
})();
