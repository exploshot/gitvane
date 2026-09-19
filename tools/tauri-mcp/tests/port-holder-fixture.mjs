import { createServer } from 'node:net';

const port = Number(process.argv[2]);
const host = process.argv[3];
const server = createServer();
server.listen({ port, host }, () => process.stdout.write('LISTENING\n'));
