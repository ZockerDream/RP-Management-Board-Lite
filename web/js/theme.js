// Hell/Dunkel und Akzentfarbe schon vor dem ersten Bild setzen, damit nichts aufblitzt
(() => {
  const get = (key, fallback) => { try { return JSON.parse(localStorage.getItem(key)) || fallback; } catch { return fallback; } };
  let theme = get('bm-theme', 'system');
  if (theme === 'system') theme = matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  document.documentElement.dataset.theme = theme;
  document.documentElement.dataset.accent = get('bm-accent', 'indigo');
})();
