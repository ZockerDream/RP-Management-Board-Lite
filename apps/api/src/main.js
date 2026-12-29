import { fileURLToPath } from 'node:url';
import Fastify from 'fastify';
import fastifyStatic from '@fastify/static';
import pg from 'pg';

const pool = new pg.Pool({ connectionString: process.env.DATABASE_URL, connectionTimeoutMillis: 3000 });
pool.on('error', (err) => console.error('Datenbankverbindung verloren:', err.message));

const app = Fastify({ logger: true });

app.get('/ready', async (request, reply) => {
  try {
    await pool.query('select 1');
    return { status: 'ok' };
  } catch (err) {
    request.log.error(err);
    return reply.code(503).send({ status: 'db_unavailable' });
  }
});

await app.register(fastifyStatic, {
  root: process.env.STATIC_DIR ?? fileURLToPath(new URL('../../web/public', import.meta.url)),
});

for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, async () => {
    await app.close();
    await pool.end();
  });
}

await app.listen({ host: '0.0.0.0', port: 3000 });
