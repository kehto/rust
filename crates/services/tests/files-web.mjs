// Rebuild with node crates/services/tests/files-web.mjs <built kehto/web root>
// and compare stdout to files-web.json. No network or private keys are used.
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const root = resolve(process.argv[2]);
const reference = execFileSync('git', ['rev-parse', 'HEAD'], {cwd: root, encoding: 'utf8'}).trim();
if (reference !== 'cce65053597a0145130761c2a3689e3a4649d55d') throw new Error('unexpected web revision');
const { createFsService, createResourceService, ResourceServiceError, createUploadService,
  createHttpUploader } = await import(pathToFileURL(resolve(root, 'packages/services/dist/index.js')));

async function capture(service, requests) {
  const cases = [];
  for (const request of requests) {
    const replies = [];
    const input = structuredClone(request);
    if (input.request?.data instanceof Array) input.request.data = Uint8Array.from(input.request.data).buffer;
    service.handleMessage('sample', input, response => replies.push(response));
    await new Promise(resolve => setImmediate(resolve));
    cases.push({request, replies});
  }
  return cases;
}

const file = {path:'/shared/hello', kind:'file', name:'hello', permissions:['read']};
const fs = await capture(createFsService({ backend: {
  info: () => ({roots:[],limits:{maxReadBytes:8,maxWriteBytes:8,maxWatchCount:1}}),
  pickFile: () => ({entries:[file]}),
  stat: (_,path) => ({path,kind:'file',size:5}),
  list: () => [{path:file.path,name:file.name,kind:'file',size:5}],
  read: () => ({data:'SGVsbG8=',offset:0,bytesRead:5,eof:true,size:5}),
  write: (_,path,data) => ({bytesWritten:Buffer.from(data,'base64').length,size:5}),
  mkdir() {}, remove() {}, move() {},
  watch: () => ({close(){}}),
}}), [
  {type:'fs.info',id:'i1'},
  {type:'fs.pickFile',id:'p1'},
  {type:'fs.stat',id:'s1',path:file.path},
  {type:'fs.list',id:'l1',path:'/shared'},
  {type:'fs.read',id:'r1',path:file.path},
  {type:'fs.read',id:'r2',path:'/shared/../secret'},
  {type:'fs.write',id:'w1',path:file.path,data:'SGVsbG8='},
  {type:'fs.mkdir',id:'m1',path:'/shared/docs',options:{recursive:true}},
  {type:'fs.remove',id:'d1',path:'/shared/docs',recursive:true},
  {type:'fs.move',id:'m2',fromPath:'/shared/a',toPath:'/shared/b'},
  {type:'fs.watch',id:'x1',path:'/shared'},
  {type:'fs.unwatch',id:'x2',watchId:'fs-watch-1'},
  {type:'fs.changed',id:'inbound-push'},
]);

const url = 'https://example.com/image.png';
const bytes = [0,1,2,255];
const resource = await capture(createResourceService({
  resourceInfo: {schemes:[{scheme:'https',enabled:true}],maxBytes:4,maxUrls:3},
  fetch: async requested => {
    if (requested === url) return new Response(new Uint8Array(bytes));
    if (requested === url + '?large') return new Response('large');
    throw new ResourceServiceError('not-found', 'absent');
  },
}), [
  {type:'resource.info',id:'q1'},
  {type:'resource.bytes',id:'q2',url},
  {type:'resource.bytes',id:'q2',url},
  {type:'resource.bytes',id:'q3',url:url+'?large'},
  {type:'resource.bytes',id:'q4'},
  {type:'resource.bytesMany',id:'q5',urls:[url, 'invalid', url+'?missing']},
  {type:'resource.bytesMany',id:'q6',urls:[]},
  {type:'resource.bytesMany',id:'q7',urls:[url,url,url,url]},
  {type:'resource.cancel',id:'q8'},
  {type:'resource.bytes.result',id:'inbound-reply'},
]);

const time = 1640995200;
const digest = createHash('sha256').update(Uint8Array.from(bytes)).digest('hex');
const signingPubkey = 'a'.repeat(64);
const signed = [];
const uploader = createHttpUploader({
  rails: {blossom:{servers:['https://blob.example']}, nip96:{servers:['https://nip.example/upload']}},
  signingPubkey,
  signEvent: async template => {
    signed.push(template);
    return {...template,pubkey:signingPubkey};
  },
  now: () => time,
  fetch: async (target,init) => {
    if (init.redirect !== 'manual') throw new Error('unexpected redirect policy');
    if (target === 'https://blob.example/upload') {
      return Response.json({url:'https://blob.example/'+digest, sha256:digest, size:4});
    }
    if (target === 'https://nip.example/upload') {
      return Response.json({status:'success',nip94_event:{tags:[
        ['url','https://nip.example/'+digest],['m','image/png'],['x',digest],
        ['ox',digest],['dim','1x2'],['size','4'],['blurhash','LEHV6nWB2yk8pyo0adR*.7kCMdnj'],
      ]}});
    }
    throw new Error('unexpected target');
  },
});
let sequence = 0;
const uploadService = createUploadService({
  uploader,
  uploadInfo: {rails:[{rail:'blossom',enabled:true},{rail:'nip96',enabled:true}], maxBytes:20},
  generateId: () => 'upload-' + (++sequence),
  now: () => time * 1000,
});
const upload = [];
for (const request of [
  {type:'upload.info',id:'i1'},
  {type:'upload.upload',id:'u1',request:{rail:'blossom',data:bytes,filename:'履歴.bin'}},
  {type:'upload.status',id:'s1',uploadId:'upload-1'},
  {type:'upload.upload',id:'u1',request:{data:bytes}},
  {type:'upload.upload',id:'u2',request:{rail:'nip96',data:bytes,mimeType:'image/png'}},
  {type:'upload.upload',id:'u3',request:{data:'AAEC/w=='}},
  {type:'upload.status',id:'s2'},
  {type:'upload.status',id:'s3',uploadId:'unowned'},
  {type:'upload.status.changed',id:'inbound-push'},
]) {
  const [record] = await capture(uploadService, [request]);
  const isHttp = ['u1','u2'].includes(request.id) && !record.replies[0]?.error;
  if (isHttp) {
    for (let i=0; i<100 && !record.replies.some(r=>r.type==='upload.upload.result'); i++) {
      await new Promise(resolve => setTimeout(resolve, 5));
    }
    if (record.replies.at(-1)?.result?.status !== 'complete') throw new Error('upload did not settle');
  }
  upload.push(record);
}
console.log(JSON.stringify({reference,fs,resource,upload,signed},null,2));
