import { createServer } from 'node:net';

const port = Number(process.argv[2]);
const host = process.argv[3];
if (process.argv[4] === 'stubborn') {
  process.on('SIGTERM', () => {});
  process.on('SIGINT', () => {});
}
const server = createServer();
server.listen({ port, host }, () => {
  process.stdout.write('LISTENING\n');
  if (process.send) process.send('listening');
});
