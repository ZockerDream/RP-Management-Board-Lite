// Misst den laufenden Stack: Image, Startzeit, Arbeitsspeicher, Antwortzeiten.
// Aufruf im Projektordner:  node scripts/messen.mjs <image:tag>
import { execFileSync, execFile, fork } from 'node:child_process';
import http from 'node:http';

const PORT = Number(process.env.HTTP_PORT ?? 8089);
const PROCS = 4;
const CONNS = 16; // je Prozess
const SECONDS = 6;
const RUNS = 3;
const PATHS = ['/ready', '/css/app.css'];

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const get = (path, agent) => new Promise((resolve, reject) => {
  http.get({ host: '127.0.0.1', port: PORT, path, agent, headers: { 'accept-encoding': 'identity' } }, (res) => {
    res.resume();
    res.on('end', () => resolve(res.statusCode));
  }).on('error', reject);
});

async function load(path, seconds) {
  const agent = new http.Agent({ keepAlive: true, maxSockets: CONNS });
  const times = [];
  let errors = 0;
  const end = performance.now() + seconds * 1000;
  await Promise.all(Array.from({ length: CONNS }, async () => {
    while (performance.now() < end) {
      const t = performance.now();
      try {
        if (await get(path, agent) !== 200) errors++;
      } catch { errors++; }
      times.push(performance.now() - t);
    }
  }));
  agent.destroy();
  return { times, errors };
}

if (process.env.LOAD_PATH) {
  const result = await load(process.env.LOAD_PATH, Number(process.env.LOAD_SECONDS));
  process.send(result, () => process.exit(0));
} else {
  const sh = (cmd, args) => execFileSync(cmd, args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }).trim();
  const mib = (text) => {
    const [, n, unit] = /([\d.]+)\s*([KMG]i?B|B)/.exec(text);
    return Number(n) * ({ B: 1 / 1048576, KiB: 1 / 1024, MiB: 1, GiB: 1024 }[unit] ?? 1);
  };
  const ids = ['api', 'db'].map((s) => sh('docker', ['compose', 'ps', '-q', s]));
  const memory = () => new Promise((resolve) => {
    execFile('docker', ['stats', '--no-stream', '--format', '{{.MemUsage}}', ...ids], (err, out) => resolve(out.trim().split('\n').map(mib)));
  });
  const parallel = (path, seconds) => Promise.all(Array.from({ length: PROCS }, () => new Promise((resolve) => {
    const child = fork(new URL(import.meta.url), { env: { ...process.env, LOAD_PATH: path, LOAD_SECONDS: String(seconds) } });
    child.once('message', resolve);
  })));
  const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];

  const starts = [];
  for (let i = 0; i < RUNS; i++) {
    sh('docker', ['compose', 'stop', '-t', '10', 'api']);
    const t = performance.now();
    sh('docker', ['compose', 'start', 'api']);
    while (await get('/ready').catch(() => 0) !== 200) await sleep(20);
    starts.push(performance.now() - t);
  }

  const image = sh('docker', ['image', 'inspect', '-f', '{{.Size}}', process.argv[2]]);
  console.log(`Image (laut inspect):  ${(Number(image) / 1e6).toFixed(0)} MB`);
  console.log(`Startzeit bis bereit:  ${median(starts).toFixed(0)} ms (Median aus ${RUNS})`);
  await sleep(5000);
  const [appIdle, dbIdle] = await memory();
  console.log(`RAM im Leerlauf:       App ${appIdle.toFixed(1)} MiB, PostgreSQL ${dbIdle.toFixed(1)} MiB`);

  let appPeak = 0;
  let dbPeak = 0;
  for (const path of PATHS) {
    await parallel(path, 3); // Aufwärmen
    const rps = [];
    const p50 = [];
    const p95 = [];
    let errors = 0;
    for (let i = 0; i < RUNS; i++) {
      const running = parallel(path, SECONDS);
      await sleep(SECONDS * 500);
      const [app, db] = await memory();
      appPeak = Math.max(appPeak, app);
      dbPeak = Math.max(dbPeak, db);
      const results = await running;
      const times = results.flatMap((r) => r.times).sort((a, b) => a - b);
      errors += results.reduce((n, r) => n + r.errors, 0);
      rps.push(times.length / SECONDS);
      p50.push(times[Math.floor(times.length * 0.5)]);
      p95.push(times[Math.floor(times.length * 0.95)]);
    }
    console.log(`${path.padEnd(14)} ${median(rps).toFixed(0).padStart(6)} Anfragen/s, p50 ${median(p50).toFixed(1)} ms, p95 ${median(p95).toFixed(1)} ms, Fehler ${errors}`);
  }
  console.log(`RAM unter Last:        App ${appPeak.toFixed(1)} MiB, PostgreSQL ${dbPeak.toFixed(1)} MiB`);
}
