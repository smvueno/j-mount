// Shared helpers of the promo scenes. A scene page defines window.scene(t) (t in ms) that draws exactly that moment.
const clamp=(x,a=0,b=1)=>Math.min(b,Math.max(a,x)), P=(t,a,b)=>clamp((t-a)/(b-a));
const inOut=x=>x<.5?4*x*x*x:1-Math.pow(-2*x+2,3)/2, outC=x=>1-Math.pow(1-x,3);
const E=(t,a,b)=>inOut(P(t,a,b)), O=(t,a,b)=>outC(P(t,a,b)), lerp=(a,b,k)=>a+(b-a)*k;
const $=id=>document.getElementById(id);
const typed=(s,t,a,cps)=>s.slice(0,Math.floor(clamp((t-a)/1000*cps,0,s.length)));
const rnd=(n)=>Math.round(n);
function put(el,o,x=0,y=0,s=1,ox){el.style.visibility=o<=.001?"hidden":"visible";el.style.opacity=o;el.style.transform=`translate(${x}px,${y}px) scale(${s})`;if(ox)el.style.transformOrigin=ox}
// a window that pops in at a and out at b (ms)
function pop(el,t,a,b,dur=380){const i=O(t,a,a+dur),o=b==null?0:E(t,b,b+dur*.8),k=i*(1-o);put(el,k,0,(1-i)*10+o*6,.965+.035*i-o*.02,"50% 40%")}
const CURSOR='<svg viewBox="0 0 22 26" width="22" height="26"><path d="M3 2v17.2l4.2-3.9 2.9 6.6 3-1.3-2.9-6.5 5.9-.3z" fill="#fff" stroke="#111" stroke-width="1.5" stroke-linejoin="round"/></svg>';
// keys: [{t,x,y,c?,hold?}]: t = when the cursor ARRIVES; it leaves hold ms (default 0) after the previous key's arrival. c = click on arrival.
function makeCursor(stage,keys){
  const cur=document.createElement("div");cur.id="cur";cur.innerHTML=CURSOR;const rip=document.createElement("div");rip.id="rip";stage.append(rip,cur);
  return t=>{
    const X=k=>{try{return k._x=typeof k.x==="function"?k.x():k.x}catch(e){return k._x??0}}, Y=k=>{try{return k._y=typeof k.y==="function"?k.y():k.y}catch(e){return k._y??0}};   // x,y may be functions: the target moves with the layout
    let x=X(keys[0]),y=Y(keys[0]);
    for(let i=1;i<keys.length;i++){const a=keys[i-1],b=keys[i],t0=Math.min(a.t+(a.hold||0),b.t);
      if(t>=b.t){x=X(b);y=Y(b)}else if(t>t0){const k=inOut(P(t,t0,b.t));x=lerp(X(a),X(b),k);y=lerp(Y(a),Y(b),k);break}else{x=X(a);y=Y(a);break}}
    const first=keys[0], last=keys[keys.length-1];
    const o=Math.min(P(t,first.t,first.t+250),1-P(t,last.t+(last.stay||0),last.t+(last.stay||0)+350));
    let press=1;let rk=0,ro=0,rx=0,ry=0;
    keys.forEach(k=>{if(!k.c)return;const d=t-(k.t+60);
      if(d>-90&&d<130)press=.86;
      if(d>=0&&d<520){rk=d/520;ro=1;rx=X(k);ry=Y(k)}});
    cur.style.opacity=o;cur.style.transform=`translate(${x-3}px,${y-2}px) scale(${press})`;
    rip.style.opacity=ro?(1-rk)*.9*o:0;rip.style.transform=`translate(${rx}px,${ry}px) scale(${.35+rk*1.3})`;
    return {x,y,click:ro}};
}
function sw(el,k){el.querySelector(".g").style.opacity=k;el.querySelector(".kn").style.transform=`translateX(${14*k}px)`}
const ICON_DARK="../../../ui/menuicon-dark.png";
const SVG={wifi:'<svg width="18" height="14" viewBox="0 0 18 14" fill="none" stroke="#111" stroke-width="1.7" stroke-linecap="round"><path d="M1.5 5c4.2-4 10.8-4 15 0M4 8c2.8-2.6 7.2-2.6 10 0M6.6 10.8c1.4-1.2 3.4-1.2 4.8 0"/><circle cx="9" cy="12.6" r=".7" fill="#111"/></svg>',
 batt:'<svg width="27" height="13" viewBox="0 0 27 13"><rect x=".6" y=".6" width="22" height="11.8" rx="3.3" fill="none" stroke="#111" stroke-opacity=".5"/><rect x="2" y="2" width="17" height="9" rx="2" fill="#111"/><path d="M24.6 4.2v4.6c1-.3 1.7-1.2 1.7-2.3s-.7-2-1.7-2.3z" fill="#111" fill-opacity=".5"/></svg>',
 search:'<svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="#111" stroke-width="1.6" stroke-linecap="round"><circle cx="6.8" cy="6.8" r="4.6"/><path d="M10.3 10.3L14 14"/></svg>',
 ctrl:'<svg width="17" height="14" viewBox="0 0 18 14" fill="#111"><rect x="1" y="1" width="16" height="5" rx="2.5" opacity=".9"/><rect x="1" y="8" width="16" height="5" rx="2.5" opacity=".9"/><circle cx="5" cy="3.5" r="1.7" fill="#fff"/><circle cx="13" cy="10.5" r="1.7" fill="#fff"/></svg>'};
function menubarHTML(app,menus,clock){return `<div id="mb"><span class="m" style="margin-left:4px"></span><span class="m b">${app}</span>${menus.map(m=>`<span class="m">${m}</span>`).join("")}
 <div class="r"><span class="jm" id="jmicon"><img src="${ICON_DARK}" alt=""></span>${SVG.batt}${SVG.wifi}${SVG.search}${SVG.ctrl}<span>${clock}</span></div></div>`}
const FOLDER='<svg viewBox="0 0 64 52" width="100%" height="100%"><defs><linearGradient id="fa" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#7cc8f8"/><stop offset="1" stop-color="#3b9cf0"/></linearGradient><linearGradient id="fb" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#9ad7fb"/><stop offset="1" stop-color="#52b0f4"/></linearGradient></defs><path d="M4 9c0-2.8 2.2-5 5-5h13.5c1.7 0 3 .7 4 2l2 2.6H55c2.8 0 5 2.2 5 5V43c0 2.8-2.2 5-5 5H9c-2.8 0-5-2.2-5-5z" fill="url(#fa)"/><path d="M4 16.5c0-2.8 2.2-5 5-5h46c2.8 0 5 2.2 5 5V43c0 2.8-2.2 5-5 5H9c-2.8 0-5-2.2-5-5z" fill="url(#fb)"/></svg>';
// the panel, as the real one (ui/index.html). rows: [{id,name}]
function panelHTML(rows,opts={}){return `<div class="shell" id="shell"><header><span class="logo"><img src="${ICON_DARK}" alt="">MOUNT</span>
 <span class="ibx" id="padd"><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M8 3v10M3 8h10"/></svg></span>
 <span class="ibx"><svg viewBox="0 0 16 16" fill="currentColor"><circle cx="3" cy="8" r="1.4"/><circle cx="8" cy="8" r="1.4"/><circle cx="13" cy="8" r="1.4"/></svg></span></header>
 ${opts.wait?`<div id="wait"><div class="wh" id="whead">1 waiting for you</div><div id="wlist"></div></div>`:""}
 <div id="drives">${rows.map(r=>`<div class="d off" id="d_${r.id}"><span class="dot"></span><div class="t"><div class="n">${r.name}</div><small></small></div><span class="sw2"><b class="g"></b><i class="kn"></i></span></div>`).join("")}</div>
 ${opts.act===false?"":`<div id="act"><div class="prog" id="abar"><i></i></div><div class="fl head"><span id="ahead"></span><span class="lnk" style="margin-left:auto;color:var(--acc);white-space:nowrap">All activity ›</span></div><div id="alist"></div></div>`}</div>`}
// set a drive row: k = 0..1 switch, text = grey line, status colour
function drive(id,k,text,dot){const r=$("d_"+id);r.classList.toggle("off",k<.5);sw(r.querySelector(".sw2"),k);const s=r.querySelector("small");s.textContent=text||"";s.style.display=text?"block":"none";
  const d=r.querySelector(".dot");d.style.background=dot||(k<.5?"var(--off)":"var(--ok)");d.style.opacity=1}
function fileRow(arrow,name,val,fin){return `<div class="fl${fin?" fin":""}"><span class="i">${fin?"✓":arrow}</span><span class="n">${name}</span><span class="v">${val}</span></div>`}
async function ready(){await document.fonts.ready;await Promise.all([...document.images].map(i=>i.complete?1:new Promise(r=>{i.onload=i.onerror=r})))}
