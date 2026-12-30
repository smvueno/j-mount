// test stub for window.__TAURI__ (preview only)
(function(){
const mounts=[{id:"m2",name:"Photo Archive",dir:"/Users/x/Mounts/Photo Archive",status:"connected",uploading:2,queued:5,cacheBytes:3.2e9,lastError:"",settings:{cacheMaxGB:50,cacheMaxHours:24,minFreeGB:20,readOnly:false,connectAtLogin:true,requireVpn:false,extraFlags:""}},
 {id:"m3",name:"Weddings <b>2024</b>",dir:"/Users/x/Mounts/Archive",status:"error",uploading:0,queued:0,cacheBytes:0,lastError:"boom",settings:{}},
 {id:"m4",name:"Backups",dir:"/Users/x/Mounts/Test",status:"disconnected",uploading:0,queued:0,cacheBytes:0,lastError:"",settings:{}},
 {id:"m5",name:"Office server",provider:"sftp",dir:"/Users/x/Mounts/Office server",status:"connected",compat:true,uploading:0,queued:0,cacheBytes:2e9,lastError:"",settings:{}}];
// what the backend adds to every mount (docs/connections.md): provider, caps, service. A drive without them is Google Drive.
mounts.forEach(m=>{if(m.provider==='sftp'){m.caps={link:false,people:false,hashes:['md5','sha1'],poll:false};m.service='SFTP server'}else{m.provider='drive';m.caps={link:true,people:true,hashes:['md5','sha1','sha256'],poll:true};m.service='Google Drive'}});
const state={vpn:true,keepOnQuit:true,junkBlocked:3,totals:{uploading:2,queued:5,errored:0},mounts,
 transfers:[{name:"2026/a/DSC04211.ARW",mount:"Photo Archive",dir:"up",pct:62,size:47e6,speed:8e6,eta:4},{name:"2026/a/DSC04212.ARW",mount:"Photo Archive",dir:"down",pct:35,size:4.7e6,speed:7e6,eta:90}],
 recent:[{name:"2026/a/DSC04210.ARW",mount:"Photo Archive",dir:"up",done:true,size:47e6}],
 queued:[1,2,3,4,5].map(i=>({name:"2026/a/Q"+i+".ARW",mount:"Photo Archive",size:46e6}))};
const hist=[];for(let i=0;i<60;i++)hist.push({ts:1797000000-i*4000,name:"2026/+2026-03-14 Kyoto/DSC0"+(4000+i)+".ARW",mount:"Photo Archive",mountDir:"/Users/x/Mounts/Photo Archive",dir:i%3?"up":"down",size:47e6-i*1e5});
hist.unshift({ts:1797000500,name:"2026/+2026-03-14 Kyoto/Rejects",mount:"Photo Archive",mountDir:"/Users/x/Mounts/Photo Archive",dir:"del",folder:true,files:214,size:9.8e9},
  {ts:1797000400,name:"2026/+2026-03-14 Kyoto/a very long file name from a camera card that goes on and on DSC04001.ARW",mount:"Photo Archive",mountDir:"/Users/x/Mounts/Photo Archive",dir:"del",size:47e6});
const many=+new URLSearchParams(location.search).get('__many')||0;
if(many){const st=['error','vpn','connecting'];for(let i=0;i<many;i++)mounts.push({id:'x'+i,name:['Client','Wedding','School','Archive'][i%4]+' '+i,dir:'/m/x'+i,status:i<3?st[i]:(i<many*0.4?'connected':'disconnected'),uploading:0,queued:0,cacheBytes:0,lastError:''})}
if(new URLSearchParams(location.search).get('__idle')){state.transfers=[];state.queued=[];state.recent=[];state.totals={uploading:0,queued:0,errored:0}}
const R={
 get_state:()=>state, get_mount:a=>mounts.find(m=>m.id===a.id)||mounts[0],
 get_app:()=>({aiApprovedPeople:["anna@example.com"],aiViewLinks:true,aiLinksPerDay:20,launchAtLogin:true,keepMountsOnQuit:true,notifications:true,vpnOnlyAll:false,bwLimitMB:0,blockJunk:true,rcloneVersion:"rclone v1.76.1",cacheSize:"3.2 GB",cacheDir:"/Users/x/Library/Application Support/j-mount/cache",logsDir:"/x/logs",junkProtection:false}),
 get_history:()=>hist, setup_status:()=>({googleKey:true,google:true,mounts:1,volumeAccess:"ok",finderExt:"off",launchAtLogin:true,blockJunk:false}),
 upload_targets:()=>({templates:[{id:"t1",mountId:"m2",name:"Customer Photos",transferMode:"copy",conflictLabel:"Skip existing files",dest:"Photo Archive / 2026 / +2026-03-14 Kyoto",shortcut:"beside"},{id:"t2",mountId:"m2",name:"Archive by type",transferMode:"move",conflictLabel:"Skip existing files",dest:"Photo Archive / (capture date) Kyoto / (each file type)",shortcut:"none"},{id:"t3",name:"Old drive",transferMode:"copy",conflictLabel:"Skip existing files",error:"This template's drive no longer exists. Edit the template."}],running:false}), upload_start:()=>null,
 pick_path:a=>window.__HOME+(a.folder?"/Pictures/Suzuki+2025-11-02 Nara/Selects":"/Pictures/Suzuki+2025-11-02 Nara/Selects/a.jpg"),
 upload_dry_run:a=>({dests:a.id==="t2"?[{dest:"Photo Archive / 2026-03-14 Kyoto / JPEG",files:6,upload:4},{dest:"Photo Archive / 2026-03-14 Kyoto / RAW",files:8,upload:8}]:[],upload:12,uploadBytes:5.6e8,transferMode:"copy",dest:"Photo Archive / Clients",files:14,bytes:6e8,skipped:2,excluded:3,uploadSample:["a.ARW","b.ARW"],excludedSample:["x.psd"]}),
 share_info:()=>({name:"+2026-03-14 Kyoto",isFolder:true,mount:"Photo Archive",sharedDrive:true,driveId:"0A",link:"https://drive.google.com/drive/folders/abc?usp=drivesdk",limited:false,canLimit:true,me:"me@x.com",
   permissions:[{id:"p1",type:"user",role:"organizer",displayName:"Me",emailAddress:"me@x.com",permissionDetails:[{inherited:true,permissionType:"member"}]},{id:"p2",type:"user",role:"reader",displayName:"Client <i>A</i>",emailAddress:"client@gmail.com",permissionDetails:[{inherited:false}]}]}),
 remove_check:()=>({name:"Photo Archive",dir:"/Users/x/Mounts/Photo Archive",connected:true,uploading:1,queued:2,dirty:0,dirtyFiles:[],orphans:0,cacheBytes:3.2e9,sharedLogin:false}),
 conn_test:async a=>{await new Promise(r=>setTimeout(r,1200));const p=a.params||{};
   if(p.pass==="wrong")throw "Could not sign in: wrong user name or password";
   if(p.host==="nohost")throw "Could not find the server. Check the address.";
   if(p.host==="closed")throw "Could not reach the server. Check the address and port.";
   if(a.folder==="missing")throw "That folder does not exist on the server.";
   return {remote:"jm-"+a.kind+"1",folders:p.host==="empty"?0:p.host==="one"?1:14}},
 conn_test_saved:async a=>{await new Promise(r=>setTimeout(r,600));if(a.folder==="missing")throw "That folder does not exist on the server.";return {remote:"jm-sftp9",folders:3}},
 conn_folders:async a=>{await new Promise(r=>setTimeout(r,250));const f=a.folder.replace(/\/$/,"")||a.folder;
   const D={"":["projects","backups","写真 A",".ssh"],"/":["etc","home","root","srv","var","workspace","a very long folder name that goes on and on and on and does not fit in the window at all"],"/var":["log","www"],"/workspace":["app","<b>x</b>"],"/etc":Array.from({length:60},(_,i)=>"conf"+i),projects:["website"]};
   if(f==="/root")throw "This user name is not allowed to open that folder.";if(f==="missing")throw "That folder does not exist on the server.";return D[f]||[]},
 conn_info:a=>{const q=new URLSearchParams(location.search),k=q.get("__kind")||"sftp",P={host:"files.example.com",port:"2222",user:"bob",key_file:"",tls:false,url:"",vendor:"",share:"",domain:""},key=q.get("__key")==="1";
   if(key)P.key_file="/Users/x/.ssh/id_ed25519"; if(k==="ftp"){P.port="21";P.tls=true} if(k==="webdav"){P.url="https://cloud.example.com:2078/remote.php/dav";P.vendor="nextcloud";delete P.host} if(k==="smb"){P.port="445";P.share="Photos";P.domain="WORK"}
   return {kind:k,name:"Office server",folder:k==="webdav"?"":"写真 A",usesKey:key,hasPass:!q.get("__nopass"),params:P}},
 conn_update:async a=>{await new Promise(r=>setTimeout(r,900));const p=a.params||{};
   if(p.pass==="wrong")throw "Could not sign in: wrong user name or password";
   if(a.folder==="dup")throw "DUPLICATE:Archive";
   if(a.folder==="other"&&!a.confirmMove)throw "MOVE";
   return {moved:a.folder==="other"}},
 safe_status:()=>({state:new URLSearchParams(location.search).get("__safe")||"off"}), safe_protect:async()=>{await new Promise(r=>setTimeout(r,1500));if(new URLSearchParams(location.search).get("__safefail"))throw "Some files are still uploading. Let them finish, then try again."},
 secret_prompt:()=>new URLSearchParams(location.search).get("__gone")?Promise.reject("This question is no longer open."):({field:"password",purpose:"add the mount “Office server” on the SFTP server “files.example.com” as “bob”",client:"claude-code"}),
 secret_answer:()=>null,
 ask_prompt:()=>({heading:"“Team Files” is not connected",text:"Connect it and open this folder?",yes:"Connect"}),
 ask_answer:()=>null,
 ai_info:()=>({program:"/Applications/J-MOUNT.app/Contents/MacOS/jmount",problem:new URLSearchParams(location.search).get("__aiprob")||null,today:+(new URLSearchParams(location.search).get("__aitoday")||14),last:"drive connect at 13:40",log:"/x/config/ai-log.jsonl"}),
 ai_pending:()=>{const n=new URLSearchParams(location.search).get("__ai"),L=[{job:"j1",client:"Claude Code",what:"wants to share \u201cWedding 2026-11\u201d with anna@example.com (can view)",since:1797000000},
   {job:"j2",client:"Claude Code",what:"wants to point Studio NAS at a different server (nas2.local) "+"and a very long explanation that goes on and on to see how it wraps in the narrow panel ".repeat(3),since:1797000300},
   {job:"j3",client:"Local AI",what:"wants to delete the template \u201cOld\u201d",since:1797000600}];
   return (window.__aiGone||[]).length?L.slice(0,+n||0).filter(x=>!window.__aiGone.includes(x.job)):L.slice(0,+n||0)},
 ai_decide:a=>{if(new URLSearchParams(location.search).get("__aierr"))throw "This question was already answered or has run out of time.";(window.__aiGone=window.__aiGone||[]).push(a.job)},
 wizard_create:()=>"m8", conn_create:a=>{if((a.name||"").toLowerCase()==="dup"&&!a.force)throw "DUPLICATE:Office server";return "m9"},
 choose_file:()=>"/Users/x/.ssh/id_ed25519", google_key_set:()=>!new URLSearchParams(location.search).get("__nokey")||!!window.__key, open_win:a=>{if(a.name==="key")setTimeout(()=>window.__key=true,2500)},
 wizard_signin:()=>new Promise(r=>setTimeout(()=>r("jm-x"),300)), wizard_drives:()=>[{id:"",name:"My Drive"},{id:"0A",name:"Customer <Share>"}],
 wizard_folders:()=>Array.from({length:14},(_,i)=>({id:"f"+i,name:"Folder "+i+" & co"})),
};
// the real code, in a sandbox (see dev/preview.py)
for(const c of ["tpl_list","tpl_save","tpl_delete","tpl_try","part_save","part_delete","file_facts","name_examples","name_learn","name_read"])
 R[c]=async a=>{const r=await (await fetch("/__engine/"+c,{method:"POST",body:JSON.stringify(a)})).json();if("err" in r)throw r.err;return r.ok};
const L={};window.__emit=(n,payload)=>(L[n]||[]).forEach(f=>f({payload}));window.__calls=[];window.__errs=[];window.addEventListener('error',e=>window.__errs.push(e.message));window.addEventListener('unhandledrejection',e=>window.__errs.push('rej:'+e.reason));
let size={w:innerWidth,h:innerHeight};
window.__TAURI__={
 core:{invoke:async(c,a)=>{window.__calls.push([c,a]);return R[c]?R[c](a||{}):null}},
 event:{listen:async(n,f)=>{(L[n]=L[n]||[]).push(f);return()=>{}}},
 dpi:{LogicalSize:function(w,h){this.width=w;this.height=h}},
 window:{getCurrentWindow:()=>({label:new URLSearchParams(location.search).get("__label")||location.pathname.replace(/\W/g,""),
   setSize:async s=>{size={w:s.width,h:s.height};window.__setSize=size},scaleFactor:async()=>1,innerSize:async()=>({height:size.h,width:size.w}),center:async()=>{},close:()=>{window.__closed=true}})}
};
})();
