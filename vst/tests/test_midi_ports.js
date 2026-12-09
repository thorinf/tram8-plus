const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync(`${__dirname}/../source/ui.html`, 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)[1];
const ports = ['Port 0', 'Port 1'];

function openEditor(postMessage) {
  const element = () => ({
    children: [], classList: {add() {}, remove() {}},
    appendChild(child) { this.children.push(child); },
    setAttribute(name, value) { this[name] = value; },
    set innerHTML(value) { this.children = []; }
  });
  const elements = new Map();
  const document = {
    getElementById(id) {
      if (!elements.has(id)) elements.set(id, element());
      return elements.get(id);
    },
    createElement: element,
    addEventListener(event, callback) { callback(); }
  };
  const context = vm.createContext({
    document, setTimeout() {},
    window: {webkit: {messageHandlers: {tram8: {postMessage}}}}
  });
  vm.runInContext(script, context);
  return {tram8: vm.runInContext('tram8', context), document};
}

for (const selected of [-1, 0, 1]) {
  let output = selected;
  const messages = [];
  const postMessage = message => {
    messages.push(message);
    if (message.type === 'setMidiPort') output = message.index;
  };
  for (let reopen = 0; reopen < 2; reopen++) {
    messages.length = 0;
    const {tram8, document} = openEditor(postMessage);
    const picker = document.getElementById('midi-port');
    assert.deepEqual(messages.map(message => message.type), ['ready']);
    messages.length = 0;
    tram8.setMidiPorts(ports);
    assert.equal(output, selected, 'enumeration must preserve the output');
    assert.equal(messages.length, 0, 'enumeration must not post setMidiPort');
    assert.equal(picker.children[0].textContent, 'No output');
    tram8.setMidiPort(selected);
    assert.equal(picker.value, String(selected));
    tram8.setMidiPorts(ports);
    assert.equal(messages.length, 0, 'selection replies and refreshes are read-only');
    assert.equal(picker.children[selected + 1].textContent, selected < 0 ? 'No output' : ports[selected]);
  }
}

const messages = [];
const {tram8, document} = openEditor(message => messages.push(message));
const settings = document.getElementById('settings');
const settingsButton = document.getElementById('settings-button');
settings.hidden = true;
settingsButton.onclick({currentTarget: settingsButton});
assert.equal(settings.hidden, false);
assert.equal(settingsButton['aria-expanded'], 'true');
settingsButton.onclick({currentTarget: settingsButton});
assert.equal(settings.hidden, true);
assert.equal(settingsButton['aria-expanded'], 'false');
const sysexMode = document.getElementById('sysex-mode');
tram8.handleNativeEvent({type:'state', fixedSysEx:true});
assert.equal(sysexMode.value, '1');
messages.length = 0;
sysexMode.value = '0';
sysexMode.onchange({currentTarget: sysexMode});
assert.equal(messages[0].type, 'setFixedSysEx');
assert.equal(messages[0].fixed, 0);
tram8.setMidiPort(1); // A reply can arrive before enumeration completes.
tram8.setMidiPorts(ports);
const picker = document.getElementById('midi-port');
assert.equal(picker.value, '1');
assert.equal(picker.children[2].textContent, ports[1]);
messages.length = 0;
for (const index of [0, -1, 1]) {
  picker.value = String(index);
  picker.onchange({currentTarget: picker});
  assert.equal(messages.length, 1, 'only an explicit selection posts a command');
  assert.equal(messages[0].type, 'setMidiPort');
  assert.equal(messages[0].index, index);
  tram8.setMidiPort(index);
  assert.equal(picker.value, String(index));
  messages.length = 0;
}
tram8.setMidiPorts([]);
assert.equal(picker.value, '1');
assert.equal(picker.children[1].textContent, 'Output unavailable');
assert.equal(picker.children[1].disabled, true);
tram8.setMidiPort(-1);
assert.equal(picker.value, '-1');
assert.equal(picker.children[0].textContent, 'No output');
assert.equal(messages.length, 0);
console.log('MIDI port enumeration and editor reopen regressions passed');
