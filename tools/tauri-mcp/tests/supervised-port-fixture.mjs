import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { superviseChild } from '../supervised-child.mjs';

const fixtureDirectory = dirname(fileURLToPath(import.meta.url));
const fixtureName = process.argv[5] === 'tree'
  ? 'port-leader-fixture.mjs' : 'port-holder-fixture.mjs';
const holderFixture = resolve(fixtureDirectory, fixtureName);
const port = process.argv[2];
const host = process.argv[3];
const watchedPid = process.argv[4] ? Number(process.argv[4]) : null;
const supervision = superviseChild(process.execPath, [holderFixture, port, host], {
  stdio: ['ignore', 'inherit', 'inherit'],
  watchedPid,
  parentCheckMs: 25,
  killGraceMs: 500,
});
const result = await supervision.done;
process.exitCode = result.code ?? (result.signal ? 1 : 0);
