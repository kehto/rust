// Regenerate with node crates/services/tests/devices-web.mjs <built kehto/web root>.
// Runs the public reference handlers with approved in-memory host hooks.
import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(process.argv[2]);
const reference = execFileSync('git', ['rev-parse', 'HEAD'], {cwd: root, encoding: 'utf8'}).trim();
if (reference !== 'cce65053597a0145130761c2a3689e3a4649d55d') throw new Error('unexpected web revision');
const { createSerialService, createBleService, createWebrtcService, createGamepadService } =
  await import(pathToFileURL(resolve(root, 'packages/services/dist/index.js')));

function approved(service, pushes = []) {
  service.onRegistered({
    async authorizeOperation(windowId, operation, requirements, execute) {
      return { status: 'executed', value: await execute(new AbortController().signal) };
    },
    sendToEligibleNapplet(windowId, message) {
      pushes.push({ windowId, message });
      return true;
    },
  });
  return service;
}

async function capture(service, requests) {
  const cases = [];
  for (const [type, fields, windowId = 'one'] of requests) {
    const replies = [];
    const request = { type, id: String(cases.length + 1), ...fields };
    service.handleMessage(windowId, request, response => replies.push(response));
    await new Promise(resolve => setImmediate(resolve));
    cases.push({ windowId, request, replies });
  }
  return cases;
}

const serial = await capture(approved(createSerialService({
  open: (request, context) => context.authorizeDevice('serial:device:controller', () => {
    context.emit({type:'data', sessionId: 'serial-1', data:[79, 75, 10]});
    return { session: { id:'serial-1', state:'open', info:{ usbVendorId:9025 } } };
  }),
  write() {}, close() {},
})), [
  ['serial.open', { request: { options: { baudRate: 0 } } }],
  ['serial.open', { request: { filters:[{usbVendorId:9025}], options:{baudRate:115200}, label:'controller' } }],
  ['serial.write', { sessionId:'serial-1', data:[112, 105, 110, 103, 10] }],
  ['serial.write', { sessionId:'serial-1', data:[256] }],
  ['serial.write', { sessionId:'serial-1', data:[13] }, 'two'],
  ['serial.close', { sessionId:'serial-1', reason:'done' }],
  ['serial.write', { sessionId:'serial-1', data:[] }],
  ['serial.write', { sessionId:'serial-1', data:[-1] }],
]);

const service = '0000180f-0000-1000-8000-00805f9b34fb';
const characteristic = '00002a19-0000-1000-8000-00805f9b34fb';
const target = {service, characteristic};
const ble = await capture(approved(createBleService({
  open: (request, context) => context.authorizeDevice('ble:device:meter', () => ({
    session: { id:'ble-1', state:'open', device: { id:'meter-1', name:'Battery', services:[service] } },
  })),
  services: () => [{ uuid:service, characteristics:[{uuid:characteristic, properties:{read:true, notify:true}}] }],
  read: () => [87], write() {}, subscribe() {}, unsubscribe() {}, close() {},
})), [
  ['ble.open', { request:{ acceptAllDevices:true, filters:[] } }],
  ['ble.open', { request:{ filters:[{services:['battery_service']}], label:'controller' } }],
  ['ble.services',{sessionId:'ble-1'}],
  ['ble.read',{sessionId:'ble-1', target}],
  ['ble.read',{sessionId:'ble-1', target}, 'two'],
  ['ble.write',{sessionId:'ble-1', target, data:[1, 2], options:{response:'with-response'}}],
  ['ble.write',{sessionId:'ble-1', target, data:[-1]}],
  ['ble.subscribe',{sessionId:'ble-1', target:{...target, descriptor:0x2902}}],
  ['ble.subscribe',{sessionId:'ble-1', target}],
  ['ble.unsubscribe',{sessionId:'ble-1', target}],
  ['ble.close',{sessionId:'ble-1'}, 'two'],
  ['ble.close',{sessionId:'ble-1'}],
  ['ble.services',{sessionId:'ble-1'}],
]);

const pubkey = '7'.repeat(64);
const webrtc = await capture(approved(createWebrtcService({
  planOpen: () => ({resource:'peer:' + pubkey, signalingRelayUrls:['wss://signal.example'], iceEndpoints:[]}),
  open: (request, context) => {
    context.emit({type:'state',sessionId:'sess-1',state:'open'});
    return { session:{id:'sess-1', scope:request.scope, channel:'chat', state:'open', maxPayloadBytes:4} };
  },
  send() {}, sendBytes() {}, close() {},
})), [
  ['webrtc.open',{request:{scope:{type:'direct',pubkey},channel:'chat'}}],
  ['webrtc.send',{sessionId:'sess-1',payload:'ab'}],
  ['webrtc.send',{sessionId:'sess-1',payload:'abc'}],
  ['webrtc.sendBytes',{sessionId:'sess-1',bytes:'AAEC/w=='}],
  ['webrtc.sendBytes',{sessionId:'sess-1',bytes:'AAEC/x=='}],
  ['webrtc.sendBytes',{sessionId:'sess-1',bytes:'AAAAAAA='}],
  ['webrtc.sendBytes',{sessionId:'sess-1',bytes:''}, 'two'],
  ['webrtc.close',{sessionId:'sess-1'}],
  ['webrtc.send',{sessionId:'sess-1',payload:0}],
]);

// NAP-GAMEPAD's wire example, also used by kehto/web gamepad-service.test.ts.
const pad = {index:1,id:'Xbox Wireless Controller',mapping:'standard',connected:true,timestamp:18235.4,
  axes:[0,-1,0,0],buttons:[{value:1,pressed:true,touched:true},{value:0,pressed:false,touched:false}]};
const gamepad = [];
let owner = 'one';
const input = approved(createGamepadService({readGamepads:()=>[null,pad], getFocusedWindow:()=>owner}), gamepad);
for (const windowId of ['one','two']) {
  input.handleMessage(windowId, {type:'gamepad.subscribe'}, () => {});
  await new Promise(resolve => setImmediate(resolve));
}
owner = 'two';
input.refresh();
owner = undefined;
input.refresh();
input.onUnregistered();
const descriptors = [createSerialService, createBleService, createWebrtcService, createGamepadService]
  .map(create => create({}).descriptor);
console.log(JSON.stringify({reference, descriptors, serial, ble, webrtc, gamepad}, null, 2));
