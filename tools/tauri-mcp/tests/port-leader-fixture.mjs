import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const holder = fileURLToPath(new URL('./port-holder-fixture.mjs', import.meta.url));
const child = spawn(process.execPath, [holder, ...process.argv.slice(2), 'stubborn'], {
  stdio: ['ignore', 'ignore', 'inherit', 'ipc'],
});
process.on('SIGUSR1', () => process.exit(0));
child.once('message', message => {
  if (message !== 'listening') throw new Error('Unexpected holder readiness message');
  process.stdout.write('LISTENING\n');
});
