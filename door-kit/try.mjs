#!/usr/bin/env node
// Dolton door kit, version 1: try the Dolton part of an app on your own computer.
//
// The team's machine signs the real passes, and its key never leaves it. For a
// proof on your computer this script makes a TEST key pair, and you run the app
// with the test public key as DOLTON_TEAM_KEY. Use a local or a test database:
// never write made-up rows into the team's real data.
//
//   node try.mjs key                          make the test key; prints the public key
//   node try.mjs list <origin>                the tools, as the agent "tester"
//   node try.mjs call <origin> <tool> '<json>'  one call of a tool
//   node try.mjs refuse <origin>              the four calls that the app must refuse
//
// <origin> is where the app runs, for example http://localhost:3000. It needs
// Node 20 or later and nothing else.
import { generateKeyPairSync, createPrivateKey, sign } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const FILE = path.join(os.tmpdir(), 'dolton-try-key.json');
const b64 = (bytes) => Buffer.from(bytes).toString('base64url');

function keys(fresh) {
  if (fresh || !fs.existsSync(FILE)) {
    const { publicKey, privateKey } = generateKeyPairSync('ed25519');
    fs.writeFileSync(
      FILE,
      JSON.stringify({ public: publicKey.export({ format: 'jwk' }).x, private: privateKey.export({ format: 'jwk' }) }),
      { mode: 0o600 },
    );
  }
  const kept = JSON.parse(fs.readFileSync(FILE, 'utf8'));
  return { public: kept.public, private: createPrivateKey({ key: kept.private, format: 'jwk' }) };
}

function pass(key, claim) {
  const now = Math.floor(Date.now() / 1000);
  const body = b64(JSON.stringify({ v: 2, team: 'try', iat: now, exp: now + 120, ...claim }));
  return `${body}.${b64(sign(null, Buffer.from(body), key))}`;
}

async function door(origin) {
  const at = new URL(origin).origin;
  const said = await fetch(`${at}/.well-known/dolton`);
  if (said.status !== 200) throw new Error(`${at}/.well-known/dolton answered ${said.status}: is DOLTON_TEAM_KEY set to the test key?`);
  const { dolton, tools } = await said.json();
  if (dolton !== 1 || typeof tools !== 'string' || !tools.startsWith('/')) throw new Error('the answer at /.well-known/dolton must be {"dolton": 1, "tools": "/<path>"}');
  return { at, tools: at + tools };
}

async function rpc(url, bearer, method, params) {
  const response = await fetch(url, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', ...(bearer ? { Authorization: `Bearer ${bearer}` } : {}) },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  return { status: response.status, body: await response.json().catch(() => null) };
}

const [what, origin, tool, input] = process.argv.slice(2);
if (what === 'key') {
  console.log(`Run the app with DOLTON_TEAM_KEY=${keys(true).public}`);
} else if (what === 'list' || what === 'call') {
  const { at, tools } = await door(origin);
  const agent = pass(keys().private, { aud: at, kind: 'agent', sub: 'tester' });
  const got =
    what === 'list'
      ? await rpc(tools, agent, 'tools/list', {})
      : await rpc(tools, agent, 'tools/call', { name: tool, arguments: JSON.parse(input || '{}') });
  console.log(got.status, JSON.stringify(got.body?.result ?? got.body, null, 1));
} else if (what === 'refuse') {
  const { at, tools } = await door(origin);
  const mine = keys().private;
  const other = generateKeyPairSync('ed25519').privateKey;
  const cases = [
    ['no pass', undefined],
    ['a pass that another key signed', pass(other, { aud: at, kind: 'agent', sub: 'tester' })],
    ['a pass for another app', pass(mine, { aud: 'https://another.example', kind: 'agent', sub: 'tester' })],
    ['a pass that is out of date', pass(mine, { aud: at, kind: 'agent', sub: 'tester', exp: 1 })],
    ["a person's pass", pass(mine, { aud: at, kind: 'person', sub: 'tester' })],
  ];
  let bad = 0;
  for (const [name, bearer] of cases) {
    const { status } = await rpc(tools, bearer, 'tools/list', {});
    const refused = status === 401 || status === 403;
    if (!refused) bad += 1;
    console.log(`${refused ? 'refused' : 'NOT REFUSED'} (${status}): ${name}`);
  }
  process.exit(bad ? 1 : 0);
} else {
  console.log('node try.mjs key | list <origin> | call <origin> <tool> \'<json>\' | refuse <origin>');
}
