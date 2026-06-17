const presets={
 warm:[[0,.16],[.12,.22],[.28,.58],[.44,.95],[.58,.78],[.74,.40],[.88,.20],[1,.16]],
 heart:[[0,.10],[.10,.14],[.20,.88],[.28,.28],[.38,.72],[.52,.18],[.78,.12],[1,.10]],
 casino:[[0,.18],[.08,1],[.16,.32],[.24,.90],[.36,.42],[.58,.70],[.82,.26],[1,.18]],
};
const profiles={
 'Candle':{min:.40,max:1,slow:4,med:.18,fast:.055,jitter:.12,wave:4,segments:34},
 'Oil Lamp':{min:.45,max:.90,slow:7,med:.30,fast:.035,jitter:.05,wave:2,segments:30},
 'Fireplace':{min:.35,max:1,slow:2.5,med:.12,fast:.10,jitter:.22,wave:7,segments:42},
 'Magical Crystal':{min:.45,max:.95,slow:9,med:.45,fast:.04,jitter:.08,wave:1.5,segments:26,crystal:true},
 'Steady':{min:.70,max:.70,slow:1,med:1,fast:0,jitter:0,wave:0,segments:28,steady:true},
 'Curve Editor':{min:.18,max:1,slow:3.2,med:.22,fast:.035,jitter:.08,wave:4,segments:34,curve:true},
};
const $=id=>document.getElementById(id);
const controls=['speed','amplitude','min','max','timing'];
const saveBtn=$('saveToLamp')||document.querySelector('.actions button[type="button"]');
let curve=presets.casino.map(p=>({t:p[0],v:p[1]}));
let currentConfig=null;
let savedConfig=null;
let liveTimer=0;
let liveInFlight=false;
let liveDirty=false;
let loadReady=false;
let curveSendQueued=false;

function cloneCurve(points){return points.map(p=>({t:+p.t,v:+p.v}));}
function cloneConfig(cfg){return JSON.parse(JSON.stringify(cfg));}
function deepEqual(a,b){return JSON.stringify(a)===JSON.stringify(b);}
function readState(){return{
 hostname:$('hostname').value,
 mode:$('mode').value,
 syncRole:$('syncRole').value,
 wifi:{ssid:$('ssid').value,password:$('password').value},
 effect:{speed:+$('speed').value,amplitude:+$('amplitude').value,min:+$('min').value,max:+$('max').value,timingScale:+$('timing').value,curve:cloneCurve(curve)}
};}
function applyStateToUi(cfg){
 $('hostname').value=cfg.hostname||'';
 $('mode').value=cfg.mode||'Candle';
 $('syncRole').value=cfg.syncRole||'Standalone';
 $('ssid').value=cfg.ssid||'';
 $('password').value=cfg.password||'';
 $('speed').value=cfg.effect?.speed??1;
 $('amplitude').value=cfg.effect?.amplitude??1;
 $('min').value=cfg.effect?.min??.18;
 $('max').value=cfg.effect?.max??1;
 $('timing').value=cfg.effect?.timingScale??1;
 controls.forEach(id=>{$(id).nextElementSibling.value=$(id).value;});
 if(Array.isArray(cfg.effect?.curve)&&cfg.effect.curve.length){curve=cloneCurve(cfg.effect.curve);}
 currentConfig=cloneConfig(cfg);
 redrawDirtyState();
}
function normalizeConfig(data){
 const cfg=data?.config||data||{};
 return{
  hostname:cfg.hostname||'filament-lamp',
  ssid:cfg.ssid||'casino',
  password:cfg.password||'casino0805',
  mode:cfg.mode||'Candle',
  syncRole:cfg.syncRole||'Standalone',
  effect:{
   speed:cfg.effect?.speed??1,
   amplitude:cfg.effect?.amplitude??1,
   min:cfg.effect?.min??.18,
   max:cfg.effect?.max??1,
   timingScale:cfg.effect?.timingScale??1,
   curve:Array.isArray(cfg.effect?.curve)&&cfg.effect.curve.length?cloneCurve(cfg.effect.curve):cloneCurve(curve),
  },
 };
}
function redrawDirtyState(){
 const dirty = currentConfig && savedConfig ? !deepEqual(currentConfig, savedConfig) : !!liveDirty;
 if(saveBtn) saveBtn.disabled = !dirty;
 $('status').textContent = dirty ? 'Unsaved live changes ready to save.' : 'Live lamp state matches saved config.';
}
function sampleCurve(x){for(let i=1;i<curve.length;i++){if(x<=curve[i].t){const a=curve[i-1],b=curve[i];const u=(x-a.t)/Math.max(.0001,b.t-a.t);const s=u*u*(3-2*u);return a.v+(b.v-a.v)*s}}return curve.at(-1).v}
function curvePeriod(){const mode=$('mode').value,p=profiles[mode]||profiles.Candle;return Math.max(.1,(p.slow||3.2)*(+$('timing').value||1)/(+$('speed').value||1))}
function drawCurve(now=performance.now()){const c=$('curve'),ctx=c.getContext('2d'),w=c.width,h=c.height,padB=34,plotH=h-padB,period=curvePeriod();ctx.clearRect(0,0,w,h);ctx.fillStyle='#080408';ctx.fillRect(0,0,w,h);ctx.fillStyle='rgba(255,255,255,.05)';ctx.fillRect(0,plotH,w,padB);ctx.strokeStyle='#ffffff18';ctx.lineWidth=1;for(let i=0;i<=8;i++){const x=i*w/8;ctx.beginPath();ctx.moveTo(x,0);ctx.lineTo(x,plotH);ctx.stroke();ctx.beginPath();ctx.moveTo(0,i*plotH/8);ctx.lineTo(w,i*plotH/8);ctx.stroke()}ctx.strokeStyle='#ff4fd8';ctx.lineWidth=5;ctx.beginPath();for(let x=0;x<w;x++){const y=plotH-(sampleCurve(x/w)*plotH);x?ctx.lineTo(x,y):ctx.moveTo(x,y)}ctx.stroke();for(const p of curve){ctx.fillStyle='#fff';ctx.beginPath();ctx.arc(p.t*w,plotH-p.v*plotH,9,0,Math.PI*2);ctx.fill()}ctx.fillStyle='#f1d7ef';ctx.font='700 15px system-ui';ctx.textBaseline='middle';ctx.shadowColor='#080408';ctx.shadowBlur=5;for(let i=0;i<=8;i++){const x=i*w/8,sec=i*period/8,label=`${sec.toFixed(sec<10?1:0)}s`;ctx.fillText(label,Math.min(w-40,Math.max(4,x+4)),plotH+padB/2)}ctx.shadowBlur=0;const phase=((now/1000)%period)/period,barX=phase*w;ctx.strokeStyle='#fff';ctx.lineWidth=2;ctx.shadowColor='#ff8be8';ctx.shadowBlur=12;ctx.beginPath();ctx.moveTo(barX,0);ctx.lineTo(barX,plotH);ctx.stroke();ctx.shadowBlur=0;requestAnimationFrame(drawCurve)}
function modeEnvelope(mode,t,i){const p=profiles[mode]||profiles.Candle;if(p.steady)return .5;if(p.curve)return sampleCurve((t+i*.018)%1);const slow=.5+.5*Math.sin(t*2*Math.PI/p.slow+i*.06);const med=.5+.5*Math.sin(t*2*Math.PI/p.med+i*1.7);const fast=.5+.5*Math.sin(t*2*Math.PI/(p.fast||1)+i*12.989);let v=.50+.35*(slow-.5)+.25*(med-.5)+p.jitter*(fast-.5);if(mode==='Fireplace')v+=Math.max(0,Math.sin(t*5.7+i*.41))*.18;if(mode==='Magical Crystal')v=.55+.35*Math.sin(t*.7+i*.24)**2;return Math.max(0,Math.min(1,v))}
function drawPreview(now=0){const c=$('preview'),ctx=c.getContext('2d'),w=c.width,h=c.height,st=readState(),s=st.effect,p=profiles[st.mode]||profiles.Candle;ctx.clearRect(0,0,w,h);ctx.shadowBlur=0;ctx.fillStyle='#080408';ctx.fillRect(0,0,w,h);const t=now/1000*s.speed/Math.max(.1,s.timingScale),segments=p.segments;ctx.lineCap='round';for(let i=0;i<segments;i++){const x=30+i*(w-60)/(segments-1);const env=modeEnvelope(st.mode,t,i);const baseMin=Math.max(s.min,p.min),baseMax=Math.min(s.max,Math.max(p.max,s.min));const dim=(baseMin+(baseMax-baseMin)*env)*s.amplitude;const r=8+28*Math.max(0,dim)+(st.mode==='Fireplace'?8*Math.sin(t*11+i):0);const grad=ctx.createRadialGradient(x,h/2,1,x,h/2,Math.max(4,r));grad.addColorStop(0,`rgba(255,220,250,${Math.min(1,dim)})`);grad.addColorStop(.35,p.crystal?`rgba(206,121,255,${.7*dim})`:`rgba(255,79,216,${.7*dim})`);grad.addColorStop(1,'rgba(255,79,216,0)');ctx.fillStyle=grad;ctx.beginPath();ctx.arc(x,h/2,r,0,Math.PI*2);ctx.fill()}ctx.strokeStyle=p.crystal?'#d99cff':'#ff8be8';ctx.lineWidth=10;ctx.shadowColor=p.crystal?'#9b5cff':'#ff4fd8';ctx.shadowBlur=24;ctx.beginPath();ctx.moveTo(32,h/2);for(let x=32;x<w-32;x+=8){const wiggle=p.steady?0:Math.sin(x*.055+t*p.wave)*8*(.5+s.amplitude/2);ctx.lineTo(x,h/2+wiggle)}ctx.stroke();ctx.shadowBlur=0;ctx.fillStyle='#ffffffcc';ctx.font='700 18px system-ui';ctx.fillText(st.mode,22,32);requestAnimationFrame(drawPreview)}
function drawRealEffect(now=0){const c=$('realEffect');if(!c){requestAnimationFrame(drawRealEffect);return}const ctx=c.getContext('2d'),w=c.width,h=c.height,st=readState(),s=st.effect,p=profiles[st.mode]||profiles.Candle;ctx.clearRect(0,0,w,h);ctx.shadowBlur=0;ctx.fillStyle='#080408';ctx.fillRect(0,0,w,h);const t=now/1000*s.speed/Math.max(.1,s.timingScale),steady=!!p.steady,visualT=steady?0:t*3.2;let envSum=0;for(let i=0;i<12;i++)envSum+=modeEnvelope(st.mode,t,i);const env=envSum/12;const baseMin=Math.max(s.min,p.min),baseMax=Math.min(s.max,Math.max(p.max,s.min));const dim=Math.max(0,Math.min(1,(baseMin+(baseMax-baseMin)*env)*s.amplitude));const cy=h/2,left=70,right=w-70;const segments=12;for(let i=0;i<segments;i++){const u=i/(segments-1),x=left+u*(right-left),pulse=steady?1:.70+.30*Math.sin(t*5.2+i*.8);const glow=ctx.createRadialGradient(x,cy,2,x,cy,40+120*dim*pulse);glow.addColorStop(0,p.crystal?`rgba(225,197,255,${.90*dim})`:`rgba(255,228,252,${.90*dim})`);glow.addColorStop(.22,p.crystal?`rgba(206,121,255,${.75*dim})`:`rgba(255,79,216,${.75*dim})`);glow.addColorStop(1,'rgba(255,79,216,0)');ctx.fillStyle=glow;ctx.beginPath();ctx.arc(x,cy,40+120*dim*pulse,0,Math.PI*2);ctx.fill()}ctx.lineCap='round';ctx.shadowColor=p.crystal?'#9b5cff':'#ff4fd8';ctx.shadowBlur=18+55*dim;ctx.strokeStyle=p.crystal?`rgba(218,156,255,${.42+.58*dim})`:`rgba(255,139,232,${.42+.58*dim})`;ctx.lineWidth=16;ctx.beginPath();ctx.moveTo(left,cy);for(let x=left;x<=right;x+=10){const y=cy+Math.sin((x-left)*.04+visualT)*4;ctx.lineTo(x,y)}ctx.stroke();ctx.lineWidth=6;ctx.shadowBlur=0;ctx.strokeStyle=`rgba(255,245,253,${.28+.52*dim})`;ctx.beginPath();ctx.moveTo(left,cy);for(let x=left;x<=right;x+=10){const y=cy+Math.sin((x-left)*.04+visualT)*2;ctx.lineTo(x,y)}ctx.stroke();ctx.fillStyle='#ffffffd9';ctx.font='700 18px system-ui';ctx.fillText(st.mode,22,32);ctx.fillStyle='#c9a7c9';ctx.font='14px system-ui';ctx.fillText('Single PWM channel preview',22,h-22);requestAnimationFrame(drawRealEffect)}
function updateOutputs(){for(const id of controls){const el=$(id);el.nextElementSibling.value=el.value}}
function scheduleLivePush(){
 if(!loadReady) return;
 liveDirty=true;
 redrawDirtyState();
 if(liveInFlight||liveTimer) return;
 liveTimer=requestAnimationFrame(()=>{liveTimer=0;pushLiveConfig();});
}
async function pushLiveConfig(){
 if(!loadReady) return;
 if(liveInFlight) return;
 liveInFlight=true;
 const payload=readState();
 try{
  const res=await fetch('/api/config',{method:'PUT',headers:{'content-type':'application/json'},body:JSON.stringify(payload)});
  const data=await res.json();
  const normalized=normalizeConfig(data);
  currentConfig=cloneConfig(normalized);
  if(data?.saved){savedConfig=cloneConfig(data.saved);}else if(data?.persisted){savedConfig=cloneConfig(normalized);} 
  if(Array.isArray(normalized.effect?.curve)&&normalized.effect.curve.length){curve=cloneCurve(normalized.effect.curve);}
  applyStateToUi(normalized);
  liveDirty=!!data?.dirty;
 }catch(err){
  $('status').textContent='Lamp API unavailable; preview/editing still works.';
 }finally{
  liveInFlight=false;
  redrawDirtyState();
  if(liveDirty) scheduleLivePush();
 }
}
function queueSave(){
 if(!loadReady) return;
 const payload=readState();
 $('status').textContent='Saving to lamp...';
 fetch('/api/config',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify(payload)})
  .then(r=>r.json())
  .then(data=>{
   const normalized=normalizeConfig(data);
   currentConfig=cloneConfig(normalized);
   savedConfig=cloneConfig(data?.saved||normalized);
   if(Array.isArray(normalized.effect?.curve)&&normalized.effect.curve.length){curve=cloneCurve(normalized.effect.curve);}
   applyStateToUi(normalized);
   liveDirty=false;
   redrawDirtyState();
   $('status').textContent='Saved to lamp.';
  })
  .catch(err=>{$('status').textContent='Save failed: '+err; redrawDirtyState();});
}
function makeLiveControl(id){
 const el=$(id);
 el.addEventListener('input',()=>{updateOutputs();scheduleLivePush();});
 el.addEventListener('change',()=>{updateOutputs();scheduleLivePush();});
}
for(const id of controls) makeLiveControl(id);
$('mode').addEventListener('change',()=>{scheduleLivePush();});
$('syncRole').addEventListener('change',()=>{scheduleLivePush();});
$('hostname').addEventListener('input',()=>scheduleLivePush());
$('ssid').addEventListener('input',()=>scheduleLivePush());
$('password').addEventListener('input',()=>scheduleLivePush());
if(saveBtn) saveBtn.addEventListener('click',queueSave);
$('exportJson').onclick=()=>{$('status').textContent=JSON.stringify(readState(),null,2)};
document.querySelectorAll('[data-preset]').forEach(b=>b.onclick=()=>{curve=cloneCurve(presets[b.dataset.preset]);updateCurveAndPush();});
function updateCurveAndPush(){updateOutputs();scheduleLivePush();}
$('curve').addEventListener('pointerdown',e=>{
 const c=e.currentTarget,r=c.getBoundingClientRect();
 let idx=curve.reduce((best,p,i)=>{const dx=p.t*c.width-(e.clientX-r.left)*c.width/r.width,dy=(1-p.v)*c.height-(e.clientY-r.top)*c.height/r.height,d=dx*dx+dy*dy;return d<best.d?{i,d}:{...best};},{i:0,d:1e9}).i;
 function move(ev){const x=(ev.clientX-r.left)/r.width,y=(ev.clientY-r.top)/r.height;curve[idx].t=idx===0?0:idx===curve.length-1?1:Math.min(Math.max(x,curve[idx-1].t+.01),curve[idx+1].t-.01);curve[idx].v=Math.min(1,Math.max(0,1-y));updateCurveAndPush();}
 function up(){removeEventListener('pointermove',move);removeEventListener('pointerup',up);scheduleLivePush();}
 addEventListener('pointermove',move);addEventListener('pointerup',up);
});
async function init(){
 updateOutputs();
 requestAnimationFrame(drawCurve);
 requestAnimationFrame(drawPreview);
 requestAnimationFrame(drawRealEffect);
 try{
  const res=await fetch('/api/config');
  const data=await res.json();
  const normalized=normalizeConfig(data);
  currentConfig=cloneConfig(normalized);
  savedConfig=cloneConfig(data?.saved||normalized);
  curve=cloneCurve(normalized.effect.curve);
  applyStateToUi(normalized);
  loadReady=true;
  liveDirty=!!data?.dirty;
  redrawDirtyState();
 }catch(err){
  loadReady=true;
  redrawDirtyState();
  $('status').textContent='Lamp API unavailable; preview/editing still works.';
 }
}
init();
