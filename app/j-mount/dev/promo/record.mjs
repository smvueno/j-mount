#!/usr/bin/env node
// Records the promo animations. Each scene page in scenes/ defines window.META and window.scene(t_ms): the page draws that
// exact moment, so frames are deterministic and loops are seamless. Chrome (headless, remote debugging) captures the
// frames at device scale factor 2; ffmpeg makes the mp4 (web), the gif (README) and the poster png.
//   node app/j-mount/dev/promo/record.mjs              all scenes
//   node app/j-mount/dev/promo/record.mjs hero ai-chat only these
// Needs: Google Chrome, ffmpeg, cwebp (brew webp), node 22+. Nothing is installed; work files go to the temp folder.
import {spawn, execFileSync} from 'node:child_process';
import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'; import {fileURLToPath} from 'node:url';
const HERE=path.dirname(fileURLToPath(import.meta.url)), REPO=path.resolve(HERE,'../../../..');
const CHROME='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const WEB=path.join(REPO,'site/img/promo'), DOCS=path.join(REPO,'docs/screenshots/promo');
const ALL=['hero','ai-chat','control','add-drive','templates','finder-share','og','social'];
const want=process.argv.slice(2).length?process.argv.slice(2):ALL;
const PORT=9400+Math.floor(Math.random()*400), tmp=fs.mkdtempSync(path.join(os.tmpdir(),'jm-promo-'));
fs.mkdirSync(WEB,{recursive:true}); fs.mkdirSync(DOCS,{recursive:true});
const chrome=spawn(CHROME,['--headless=new',`--remote-debugging-port=${PORT}`,`--user-data-dir=${tmp}/profile`,'--hide-scrollbars','--force-color-profile=srgb','--allow-file-access-from-files','--no-first-run','--disable-gpu-vsync','about:blank'],{stdio:'ignore'});
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
let ws,id=0;const pend=new Map();
async function connect(){for(let i=0;i<60;i++){try{const l=await (await fetch(`http://127.0.0.1:${PORT}/json`)).json();const pg=l.find(x=>x.type==='page');if(pg){ws=new WebSocket(pg.webSocketDebuggerUrl);await new Promise((a,b)=>{ws.onopen=a;ws.onerror=b});
  ws.onmessage=e=>{const m=JSON.parse(e.data);if(m.id&&pend.has(m.id)){const {res,rej}=pend.get(m.id);pend.delete(m.id);m.error?rej(new Error(JSON.stringify(m.error))):res(m.result)}};return}}catch{}await sleep(250)}throw new Error('no chrome')}
const send=(method,params={})=>new Promise((res,rej)=>{const i=++id;pend.set(i,{res,rej});ws.send(JSON.stringify({id:i,method,params}))});
const ev=async expr=>{const r=await send('Runtime.evaluate',{expression:expr,awaitPromise:true,returnByValue:true});if(r.exceptionDetails)throw new Error(JSON.stringify(r.exceptionDetails).slice(0,400));return r.result.value};
const ff=(...a)=>execFileSync('ffmpeg',['-y','-loglevel','error',...a],{stdio:['ignore','inherit','inherit']});
const kb=f=>(fs.statSync(f).size/1024).toFixed(0)+' KB';
async function load(name,w,h){await send('Emulation.setDeviceMetricsOverride',{width:w,height:h,deviceScaleFactor:2,mobile:false});
  await send('Emulation.setEmulatedMedia',{features:[{name:'prefers-color-scheme',value:'light'}]});
  await send('Page.navigate',{url:'file://'+path.join(HERE,'scenes',(name==='social'?'og':name)+'.html')+(name==='social'?'?social':'')});
  for(let i=0;i<80;i++){await sleep(150);try{if(await ev('window.READY===true'))break}catch{}}}
async function frame(t,file){await ev(`scene(${t})`);const r=await send('Page.captureScreenshot',{format:'png',fromSurface:true});fs.writeFileSync(file,Buffer.from(r.data,'base64'))}
try{
  await connect(); await send('Page.enable');
  for(const name of want){
    await load(name,1400,900); const M=await ev('window.META'); await load(name,M.w,M.h);
    const fd=path.join(tmp,name); fs.mkdirSync(fd,{recursive:true});
    if(M.still){const f=path.join(fd,'still.png');await frame(M.poster??0,f);
      for(const out of M.out){ff('-i',f,'-vf',`scale=${out.w}:${out.h}:flags=lanczos`,'-frames:v','1',path.join(REPO,out.path));console.log(name,'->',out.path,kb(path.join(REPO,out.path)),`${out.w}x${out.h}`)}
      continue}
    const fps=M.fps||24, n=Math.round(M.dur*fps/1000);
    console.log(name,`recording ${n} frames at 2x (${M.w*2}x${M.h*2})`);
    for(let i=0;i<n;i++)await frame(i*1000/fps,path.join(fd,String(i).padStart(4,'0')+'.png'));
    const mw=Math.round(M.w*(M.mp4s||1.25)/2)*2, mh=Math.round(M.h*(M.mp4s||1.25)/2)*2;
    const mp4=path.join(WEB,name+'.mp4');
    ff('-framerate',String(fps),'-i',path.join(fd,'%04d.png'),'-vf',`scale=${mw}:${mh}:flags=lanczos,format=yuv420p`,'-c:v','libx264','-preset','slower','-crf',String(M.crf||22),'-tune','animation','-movflags','+faststart','-an',mp4);
    // poster: the meaningful frame, same size as the video
    // (ffmpeg builds without libwebp exist: scale to png with ffmpeg, encode with cwebp, from Homebrew's webp)
    const pf=Math.round((M.poster??M.dur/2)*fps/1000), pp=path.join(fd,'poster.png'); ff('-i',path.join(fd,String(pf).padStart(4,'0')+'.png'),'-vf',`scale=${mw}:${mh}:flags=lanczos`,'-frames:v','1',pp);
    execFileSync('cwebp',['-quiet','-q','75',pp,'-o',path.join(WEB,name+'.webp')]);
    // gif: 12 fps, README width; shrink until it is under 3 MB
    const gif=path.join(DOCS,name+'.gif'); let gw=M.gif||800, gfps=12, cols=256;
    for(let tries=0;tries<6;tries++){
      const gh=Math.round(gw*M.h/M.w/2)*2;
      ff('-framerate',String(fps),'-i',path.join(fd,'%04d.png'),'-vf',`fps=${gfps},scale=${gw}:${gh}:flags=lanczos,split[a][b];[a]palettegen=max_colors=${cols}:stats_mode=full[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle`,'-loop','0',gif);
      if(fs.statSync(gif).size<3*1024*1024)break; if(tries==0)cols=128; else if(tries==1)gfps=10; else gw=Math.round(gw*.88/2)*2}
    console.log(name,'mp4',kb(mp4),`${mw}x${mh}`,'| gif',kb(gif),`${gw}w ${gfps}fps`,'| poster',kb(path.join(WEB,name+'.webp')));
    fs.rmSync(fd,{recursive:true,force:true});
  }
}finally{try{ws?.close()}catch{}const gone=new Promise(r=>chrome.once('exit',r));chrome.kill();await Promise.race([gone,sleep(4000)]);try{fs.rmSync(tmp,{recursive:true,force:true,maxRetries:5,retryDelay:300})}catch{}}
