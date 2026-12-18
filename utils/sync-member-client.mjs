#!/usr/bin/env node
import {readFile,writeFile,mkdir} from 'node:fs/promises';
import {resolve,dirname,join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';
const root=resolve(dirname(fileURLToPath(import.meta.url)),'..');
const args=process.argv.slice(2),check=args.includes('--check');
const targetIndex=args.indexOf('--target');
const target=targetIndex>=0?resolve(args[targetIndex+1]):resolve(root,'../my.regenerateskagit.org');
const names=['heron-client.mjs','heron-client.d.mts','svelte.mjs','svelte.d.mts','package.json'];
const manifest={},failures=[];
for(const name of names){const relative=`vendor/heron-api-client/${name}`,content=await readFile(join(root,'shared/api',name),'utf8');manifest[relative]=createHash('sha256').update(content).digest('hex');
 const path=join(target,relative);
 if(check){if(await readFile(path,'utf8').catch(()=>null)!==content)failures.push(relative);}else{await mkdir(dirname(path),{recursive:true});await writeFile(path,content);}
}
const metadata=JSON.stringify(manifest,null,2)+'\n';
if(check){if(await readFile(join(target,'heron-client-manifest.json'),'utf8').catch(()=>null)!==metadata)failures.push('heron-client-manifest.json');}
else await writeFile(join(target,'heron-client-manifest.json'),metadata);
if(failures.length){console.error(`Member API client differs: ${failures.join(', ')}`);process.exitCode=1;}else console.log(check?'Member API client matches Heron.':'Member API client synchronized.');
