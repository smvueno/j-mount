// J-MOUNT shared script. Every page loads this one file; pages must not define these names again.
// Rules and how to add a window: docs/ui-design.md
const {invoke}=window.__TAURI__.core, listen=window.__TAURI__.event.listen, $=x=>document.getElementById(x);
const W=window.__TAURI__.window, D=window.__TAURI__.dpi;
const PANEL=!!window.JM_PANEL;   // the menu-bar panel: no window sizing, no Escape-to-close

// ---- text helpers ----
const esc=s=>String(s??"").replace(/[&<>"]/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));
const el=(tag,cls,text)=>{const e=document.createElement(tag);if(cls)e.className=cls;if(text!=null)e.textContent=text;return e};
function fmtSize(b){b=+b||0; if(b>=1e12)return (b/1e12).toFixed(2)+" TB";
  if(b>=1e9) return (b/1e9).toFixed(1)+" GB";
  if(b>=1e6){const m=b/1e6; return (m<10?m.toFixed(1):m.toFixed(0))+" MB"}
  if(b>=1e3) return (b/1e3).toFixed(0)+" KB";
  return b+" B"}
const fmtEta=s=>s==null?"":s<60?s+" s":Math.round(s/60)+" min";

// ---- windows: page, title and size of every window live in one table, WINDOWS in main.rs ----
const openWin=(name,query)=>invoke("open_win",{name,query:query||""});
function closeWin(){W.getCurrentWindow().close()}

// ---- window sizing ----
// A window opens hidden, fits its height to its content, is centred and then shown. It keeps fitting when the content
// changes, until the user resizes it by hand. That size is remembered per window; the fit button forgets it again.
// Pages that load data first set window.JM_WAIT=true and call jmReady() when they have drawn.
let lastH=0, ourH=0, userSized=false, shown=false, applying=0, saveT;
const defW=window.innerWidth;   // the width from the window table; fitting never changes it, so any other width is the user's
const sizeKey="jm-size-"+(PANEL?"panel":W.getCurrentWindow().label);
const maxH=()=>window.JM_MAX_H||screen.availHeight-80;   // never taller than the screen; scroll instead
async function applySize(w,h){
  const win=W.getCurrentWindow(); applying++;
  try{
    await win.setSize(new D.LogicalSize(w,h));
    // self-correct: if the visible content area came out smaller (title bar counted), add the difference once
    await new Promise(r=>setTimeout(r,60));
    const sf=await win.scaleFactor(), inner=(await win.innerSize()).height/sf, diff=h-inner;
    if(diff>1) await win.setSize(new D.LogicalSize(w,h+diff));
    await new Promise(r=>setTimeout(r,60));
  }catch(e){console.error(e)}
  ourH=window.innerHeight; applying--;
}
function fitBtn(){let b=$("jm-fit");
  if(!b){b=el("button");b.id="jm-fit";b.type="button";b.title="Fit window to its content";b.hidden=true;
    b.innerHTML='<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10 2v4h4M6 14v-4H2M10 6l4-4M6 10l-4 4"/></svg>';
    b.onclick=()=>{try{localStorage.removeItem(sizeKey)}catch(e){} setSized(false); lastH=0; fit()};
    document.body.appendChild(b)}
  return b}
function setSized(on){userSized=on; document.body.classList.toggle("jm-sized",on); fitBtn().hidden=!on}
async function fit(){
  if(PANEL||userSized) return;
  const h=Math.ceil(document.body.scrollHeight)+6+32; // +32: room the user asked for (measured content came out ~1–2 buttons short)
  if(Math.abs(h-lastH)<2) return; lastH=h;
  await applySize(defW,Math.min(h,maxH()));
  if(!shown){ try{await W.getCurrentWindow().center()}catch(e){} }   // centre while still hidden
}
async function jmReady(){
  if(shown||PANEL) return;
  let s=null; try{s=JSON.parse(localStorage.getItem(sizeKey))}catch(e){}
  if(s&&s.w>=340&&s.h>=200){
    await applySize(Math.min(s.w,screen.availWidth-40),Math.min(s.h,maxH()));
    try{await W.getCurrentWindow().center()}catch(e){}
    setSized(true);
  } else { lastH=0; await fit(); }
  shown=true; try{await invoke("show_me")}catch(e){}
}
if(!PANEL){
  window.addEventListener("load",()=>{ if(!window.JM_WAIT) setTimeout(jmReady,30); });
  window.addEventListener("resize",()=>{
    if(!shown) return;
    if(!userSized&&(Math.abs(window.innerWidth-defW)>2||(!applying&&Math.abs(window.innerHeight-ourH)>40))) setSized(true);
    if(userSized){clearTimeout(saveT);saveT=setTimeout(()=>{try{localStorage.setItem(sizeKey,JSON.stringify({w:window.innerWidth,h:window.innerHeight}))}catch(e){}},300)}
  });
  new ResizeObserver(()=>fit()).observe(document.body);
  // Escape: an open menu first, then one step back (a page with steps sets window.JM_BACK, true = handled), then the window
  document.addEventListener("keydown",e=>{if(e.key!=="Escape")return; 
    if(menuOpen())hideMenu(); else if(!(window.JM_BACK&&window.JM_BACK()))closeWin()});
}

// ---- feedback ----
// the one done sign: call saved() after any successful change
// cache of one drive (an entry of get_state().mounts): "3.2 GB cached · frees in 1 h 40 min", or "" when there is none
// what a drive is called in a sentence: its service ("SFTP server"); a drive without one is Google Drive
const svc=m=>(m&&m.service)||"Google Drive", isGoogle=m=>!m||!m.provider||m.provider==="drive";
const svcThe=m=>{const s=svc(m); return /\s/.test(s)&&!/^(the |Google)/.test(s)?"the "+s:s};   // in a sentence: "the SFTP server", "Dropbox"
const svcIn=m=>(isGoogle(m)?"in ":"on ")+svcThe(m);   // "in Google Drive", "on the SFTP server"
const hasCache=m=>(+m.cacheBytes||0)>=1e6;
function fmtIn(sec){sec=Math.max(0,sec); if(sec<90)return "about a minute"; const h=Math.floor(sec/3600), mi=Math.round(sec%3600/60);
  return h?h+" h"+(mi?" "+mi+" min":""):mi+" min"}
function cacheText(m,timer){if(!hasCache(m))return ""; let t=fmtSize(m.cacheBytes)+" cached";
  if(timer&&m.cacheFreesAt&&!m.cacheWaiting){const left=m.cacheFreesAt-Date.now()/1000; if(left>0)t+=" · frees in "+fmtIn(left)}
  return t}
function clearCacheQuestion(m){return `Clear the cache of “${m.name}”?\n\n`+(m.status==="disconnected"?"":"The drive disconnects for a few seconds and connects again by itself. A file you have open from it is interrupted. ")
  +"Only the copies on this Mac are deleted. Nothing "+svcIn(m)+" changes."}
function saved(text){let s=$("jm-saved");
  if(!s){s=el("div");s.id="jm-saved";document.body.appendChild(s)}
  s.textContent="✓ "+(text||"Saved");s.classList.add("show");clearTimeout(s._t);s._t=setTimeout(()=>s.classList.remove("show"),1500)}
// the one error line, above the button row. fail("") clears it. Dialogs are for questions only.
function fail(text){let e=$("jm-err"); if(!e){e=el("div");e.id="jm-err"}
  const bars=[...document.querySelectorAll(".bar")].filter(x=>x.offsetParent!==null), bar=bars[bars.length-1];
  if(bar) bar.parentNode.insertBefore(e,bar); else document.body.appendChild(e);
  e.textContent=text?String(text):""; if(!PANEL) setTimeout(fit,20)}

// ---- menu: showMenu(event, [[label, action, "danger"?, grey text on the right?], "Heading", null (= divider), …], owner?) ----
// owner: what opened it (an element or a name). Pressing the same one again closes the menu: if(closeMenuOf(owner)) return;
// Buttons that open a menu carry aria-haspopup="menu", so the double-click guard lets a second press through.
let menuOwner=null;
const menuOpen=()=>{const m=$("jm-menu");return !!m&&m.style.display==="block"};
function closeMenuOf(owner){if(!menuOpen()||menuOwner!==owner)return false; hideMenu(); return true}
function hideMenu(){const m=$("jm-menu");if(m)m.style.display="none"}
function showMenu(ev,items,owner){ev.preventDefault(); menuOwner=owner??null;
  let mn=$("jm-menu"); if(!mn){mn=el("div");mn.id="jm-menu";document.body.appendChild(mn)}
  mn.replaceChildren(...items.map(it=>{if(!it)return el("hr");if(typeof it==="string")return el("small",null,it);const d=el("div",it[2],it[0]);if(it[3])d.append(el("span",null,it[3]));d.onclick=()=>{hideMenu();it[1]()};return d}));
  mn.style.display="block";
  mn.style.left=Math.max(8,Math.min(ev.clientX,window.innerWidth-mn.offsetWidth-8))+"px";
  mn.style.top=Math.max(8,Math.min(ev.clientY,window.innerHeight-mn.offsetHeight-8))+"px"}
document.addEventListener("click",e=>{if(!e.target.closest("#jm-menu"))hideMenu()});
document.addEventListener("contextmenu",e=>{if(!e.target.matches("input,textarea"))e.preventDefault()});

// ---- double-click guard: a control ignores extra clicks for a moment (no double saves, shares, removes) ----
document.addEventListener("click",e=>{if(e.detail===0) return; /* internal/synthetic click (e.g. label→switch) */
  const b=e.target.closest("button,.item,.lnk,.nav,.fold,.sw,#act,.d .t,#jm-menu div,#link");
  if(!b) return; if(b.dataset.jmLock){e.stopImmediatePropagation();e.preventDefault();return}
  b.dataset.jmLock="1"; setTimeout(()=>delete b.dataset.jmLock,b.classList.contains("sw")?1500:b.hasAttribute("aria-haspopup")?300:1000)},true);
document.addEventListener("dblclick",e=>{e.preventDefault();e.stopImmediatePropagation()},true);

// ---- questions ----
// WKWebView (Tauri on macOS) makes window.confirm return false without showing anything, and shows nothing for alert.
// So every window draws its own dialog. Use: if(await jmConfirm("Question?",{ok:"Do it",cancel:"Cancel",danger:true})){...}
const jmConfirm=(()=>{
  let chain=Promise.resolve();
  function show(message,o){
    return new Promise(res=>{
      const prev=document.activeElement;
      const ov=el("div"); ov.id="jm-ov"; ov.setAttribute("role","alertdialog"); ov.setAttribute("aria-modal","true");
      const d=el("div",o.danger?"danger":""); d.id="jm-dlg";
      const h=el("div","h"); h.append(el("span","ic",o.danger?"!":(o.noCancel?"i":"?")),el("div","m",String(message)));
      const b=el("div","b"), no=el("button",null,o.cancel||"Cancel"), yes=el("button","ok",o.ok||"OK"); no.type=yes.type="button";
      if(!o.noCancel) b.append(no);
      b.append(yes); d.append(h,b); ov.append(d); document.body.append(ov);
      const btns=o.noCancel?[yes]:[no,yes];
      function done(v){ window.removeEventListener("keydown",kh,true); ov.remove(); try{prev&&prev.focus&&prev.focus()}catch(e){} res(v); }
      function kh(e){
        if(e.key==="Escape"){ e.preventDefault(); e.stopImmediatePropagation(); done(false); }
        else if(e.key==="Tab"){ e.preventDefault(); const i=btns.indexOf(document.activeElement); btns[(i+(e.shiftKey?btns.length-1:1))%btns.length].focus(); }
      }
      window.addEventListener("keydown",kh,true);
      no.onclick=()=>done(false); yes.onclick=()=>done(true);
      (o.danger&&!o.noCancel?no:yes).focus();
    });
  }
  return (message,o)=>{ const p=chain.then(()=>show(message,o||{})); chain=p; return p; };
})();
window.alert=fail;   // nothing should call alert(); if something does, it lands in the error line
