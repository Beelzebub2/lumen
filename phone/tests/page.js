// The browser page's side of tests/page.rs, run by Node: proves itself with what it is told to, says hello, and prints
// what the phone says back.
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const web = path.join(__dirname, '..', 'web');
for (const file of ['noble.js', 'secure.js']) vm.runInThisContext(fs.readFileSync(path.join(web, file), 'utf8'), file);
const { connect, Refusal } = vm.runInThisContext('LumenSecure');

const [url, proof] = process.argv.slice(2);
const ws = new WebSocket(url);
connect(ws, JSON.parse(proof), (message) => {
  console.log(`heard ${message}`);
  ws.close();
}).then((say) => say('olá'), (error) => console.log(error instanceof Refusal ? `refused ${error.code}` : `failed ${error}`));
