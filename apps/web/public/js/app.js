const status = document.getElementById('status');
try {
  const res = await fetch('ready');
  status.textContent = res.ok ? 'Server und Datenbank laufen.' : 'Datenbank nicht erreichbar.';
} catch {
  status.textContent = 'Server nicht erreichbar.';
}
