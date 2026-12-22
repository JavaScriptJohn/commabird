// A silent, deterministic 30-second walkthrough. All UI frames come from the
// same offline HTML that is packaged for download. Coordinates are CSS pixels.
const canvas = document.querySelector('canvas');
const c = canvas.getContext('2d',{alpha:false});
const ink = '#29281f', rust = '#975214', cream = '#fffcf2';
const W = 1920, H = 1080, X = 710, Y = 157, panel = 1124;
let ui, scale, panelH;
const pictures = {};
window.prepare = async data => {
  ui = data;
  scale = panel/ui.width;
  panelH = scale*ui.height;
  for (const [name,src,opts] of data.fonts) {
    const face = new FontFace(name,'url("'+src+'")',opts);
    document.fonts.add(await face.load());
  }
  for (const [name,url] of Object.entries(data.shots)) {
    const img = new Image();
    img.src = url;
    await img.decode();
    pictures[name]=img;
  }
  await document.fonts.ready;
  c.imageSmoothingQuality = 'high';
};
const clamp = n => Math.min(1,Math.max(0,n));
const ramp = (t,a,b) => clamp((t-a)/(b-a));
const ease = u => u*u*(3-2*u);
const blend = (t,a,b) => ease(ramp(t,a,b));
const lerp = (x,y,u) => x+(y-x)*u;
function dot(x,y,r,color) {
  c.fillStyle=color; c.beginPath(); c.arc(x,y,r,0,Math.PI*2); c.fill();
}
function box(x,y,w,h,r,fill) {
  c.beginPath(); c.roundRect(x,y,w,h,r);
  if (fill) { c.fillStyle=fill; c.fill(); }
}
function text(s,x,y,sz,face,color,max=W) {
  c.font=face==='display'||face==='italic'
    ? (face==='italic'?'italic ':'')+sz+'px Display'
    : face+' '+sz+'px Inter';
  c.fillStyle=color;
  const w=c.measureText(s).width;
  if (w>max+1) throw Error('Caption too wide: '+s+' ('+Math.ceil(w)+'px)');
  c.fillText(s,x,y);
  return w;
}
function shape(d,fill) {
  c.fillStyle=fill; c.fill(new Path2D(d));
}
function star(x,y,r,color) {
  c.save(); c.translate(x,y); c.scale(r/10,r/10);
  shape('M0 -11 Q1 -1 9 0 Q1 1 0 11 Q-1 1 -9 0 Q-1 -1 0 -11',color);
  c.restore();
}
function background(a,b) {
  const g=c.createLinearGradient(0,0,W,H);
  g.addColorStop(0,a);g.addColorStop(1,b);
  c.fillStyle=g;c.fillRect(0,0,W,H);
}
function brand(color) {
  c.drawImage(pictures.bird,88,55,75,75);
  c.letterSpacing='-2px'; text('CommaBird',176,110,46,780,color); c.letterSpacing='0px';
}
function landscape(t,end) {
  background(end?'#162a38':'#fffcf4',end?'#334967':'#ffe39a');
  const warm=end?'#f9e6a7':'#ffb530', honey=end?'#ffcf61':'#a6550f';
  const color=end?cream:ink;
  const sunY=370+22*(1-blend(t,0,2.8));
  for(let i=3;i>0;i--) dot(1490,sunY,200+51*i,end?'#e8f1ff09':'#ffffff36');
  dot(1490,sunY,209,end?'#fff6ce':'#ffcf56');
  if (end) dot(1567,sunY-59,176,'#324866');
  for (let i=0;i<5;i++){
    const x=[1040,1270,1780,1827,945][i]+Math.sin(t*.7+i)*10;
    const y=[387,160,525,234,655][i];
    star(x,y,14+8*Math.sin(2.6*t+i),warm);
  }
  c.save();c.translate(Math.sin(t*.5)*9,0);
  shape('M-40 904 Q304 847 528 952 Q854 1041 1116 808 Q1358 625 1510 704 Q1712 724 1990 523 V1120 H-40Z',end?'#524969':'#efbd71');
  shape('M-40 1000 Q387 870 766 993 Q980 1012 1149 866 Q1414 668 1765 853 Q1918 893 1990 857 V1120 H-40Z',end?'#2c4256':'#e8d994');
  shape('M832 1105 Q1100 949 1271 937 Q1590 930 1698 793 Q1844 650 1990 619 V1105Z',end?'#223c46':'#a4bc79');
  for (const [x,y,n] of [[1743,791,.66],[1822,736,1.1],[1905,696,1.32],[967,988,.52],[1040,955,.74],[1114,930,.92]]){
    c.save(); c.translate(x,y); c.scale(n,n);
    shape('M0 -181 L-34 -108 L-18 -113 L-52 -56 L-31 -63 L-74 -3 Q0 -23 74 -3 L31 -63 L52 -56 L18 -113 L34 -108Z',end?'#1d3545':'#6c9862');
    c.restore();
  }
  shape('M-40 1120 V972 Q213 926 461 1006 Q699 1100 1032 967 Q1325 833 1599 935 Q1776 1015 1990 816 V1120Z',end?'#152e3b':'#578764');
  c.restore();
  shape('M1921 705 C1738 685 1649 723 1492 730 Q1205 759 1041 676 L1099 731 L980 717 Q1161 810 1536 800 Q1735 792 1921 865Z',end?'#231f2c':'#783e20');
  shape('M1921 705 C1738 685 1649 723 1492 730 Q1205 759 1041 676 L1099 731 Q1336 798 1604 759 Q1780 735 1921 764Z',end?'#664446':'#aa6031');
  shape('M1720 760 Q1852 709 1871 546 Q1821 655 1734 693Z',end?'#503239':'#7e4420');
  for(const [x,y,angle,len] of [[1840,616,.12,97],[1832,635,1.3,99],[1826,650,-.86,80],[1128,746,-1.21,103],[1097,721,-.68,108],[1085,727,-2.21,75],[1178,768,.5,72]]){
    c.save();c.translate(x,y);c.rotate(angle+.02*Math.sin(t*2+x));c.scale(len/80,len/80);
    shape('M0 0 Q-38 -43 0 -80 Q39 -48 0 0',end?'#336461':'#518854');
    shape('M0 0 Q-30 -41 0 -80 Q-6 -42 0 0',end?'#57867a':'#8eb450');
    c.restore();
  }
  c.fillStyle='#33130030';c.beginPath();c.ellipse(1457,742,160,15,0,0,Math.PI*2);c.fill();
  c.drawImage(pictures.bird,1185,239,527,527);
  brand(color);
  const d=22*(1-blend(t,0,.6));
  if(!end){
    text('You talk.',105,411+d,164,'display',color);
    const w=text('The bird ',105,585+d,164,'display',color);
    text('types.',105+w,585+d,164,'italic',honey);
    text('Voice typing for Windows, Mac and Linux',112,712+d,40,520,color,970);
    text('30-second tour   ·   Simulated dictation',113,791+d,30,580,rust,920);
  }else{
    text('Give it a',105,401+d,150,'display',color);
    text('sentence.',105,558+d,150,'italic',honey);
    text('Free and open source',112,683+d,43,560,color);
    text('commabird.com',109,798+d,71,740,honey);
  }
}

function label(t,from,step,title,caption) {
  const d=(1-blend(t,from,from+.3))*18;
  c.save(); c.translate(0,d);
  text(step,100,337,30,670,rust);
  title.forEach((s,i)=>text(s,96,462+111*i,110,i?'italic':'display',i?rust:ink,597));
  caption.forEach((s,i)=>text(s,101,691+53*i,36,500,ink,576));
  c.restore();
}
function say(t) {
  text('02   /   Sample voice',100,320,30,670,rust);
  const lines=[['“Um,', 'let’s', 'meet'],['at','three…'],['no,','four'],['tomorrow.”']];
  const starts=[6.65,7.05,7.42,7.93,8.28,9.26,9.76,10.34];
  let n=0;
  for(let row=0;row<lines.length;row++){
    let x=100;
    for (const word of lines[row]){
      const a=blend(t,starts[n],starts[n]+.19);
      const y=443+row*106+9*(1-a);
      const color=n===4&&t>9.45?'#8b8170':n===6?rust:ink;
      c.save();c.globalAlpha=.24+.76*a;
      const w=text(word,x,y,96,n===6?'italic':'display',color);
      if(n===4&&t>9.45){
        c.beginPath();c.moveTo(x-1,y-26);c.lineTo(x-1+blend(t,9.45,9.79)*w,y-37);
        c.strokeStyle=rust;c.lineWidth=5;c.lineCap='round';c.stroke();
      }
      c.restore(); x+=w+18; n++;
    }
  }
  for(let i=0;i<35;i++){
    const amp=Math.sin(Math.PI*i/34);
    const h=7+amp*64*(.22+.78*Math.pow(Math.sin(8*t+i*.8),2))*(1-blend(t,11.18,11.7));
    box(102+i*12,854-h/2,7,h,4,i<15?'#b56617':'#eca829');
  }
}
function point(target) {
  const r=ui.targets[target];
  return [r.x+r.w*.58,r.y+r.h*.58];
}
function pointer(t,a,b,start,click,fade) {
  const u=blend(t,start,click-.14), v=blend(t,click-.12,click+.2);
  const x=lerp(a[0],b[0],u),y=lerp(a[1],b[1],u)+Math.sin(u*Math.PI)*20;
  c.save();
  c.globalAlpha=blend(t,start-.17,start+.12)*(1-blend(t,fade-.22,fade));
  c.translate(x,y);
  if(v>0 && v<1){
    c.strokeStyle='rgba(206,112,4,'+(1-v)+')';c.lineWidth=4;
    c.beginPath();c.arc(0,0,10+36*v,0,Math.PI*2);c.stroke();
  }
  const k=1.32-.21*Math.sin(v*Math.PI);c.scale(k,k);
  const arrow=new Path2D('M0 0 L2 27 L9 20 L15 32 L21 29 L15 17 L25 17Z');
  c.lineJoin='round';c.strokeStyle='white';c.lineWidth=3;c.stroke(arrow);
  c.fillStyle='#24231e';c.fill(arrow);c.restore();
}
function screen(t) {
  background('#fffdf9','#f7edda');
  c.save(); c.globalAlpha=.54;
  dot(1743,35,615,'#ffecaf');dot(1720,-10,495,'#ffe191');
  c.restore();
  brand(ink);
  const badge='Offline demo   ·   Simulated dictation';
  c.textAlign='right';text(badge,1828,102,29,560,'#645538');c.textAlign='left';
  const stage=t<6.65?0:t<11.95?1:t<18.05?2:3;
  if(stage===0)label(t,3.3,'01   /   Practice',['Try a','sample.'],['On Home, choose','“Try a sample”.','Your mic stays off.']);
  if(stage===1)say(t);
  if(stage===2 && t<14.1)label(t,11.95,'03   /   Finish',['Keep the','correction.'],['Choose “Finish sample”.']);
  if(stage===2 && t>=14.1) {
    text('03   /   In the field',100,320,30,670,rust);
    const rise=15*(1-blend(t,14.1,14.42));
    text('“Let’s meet',98,467+rise,105,'display',ink,570);
    const prefix=text('at ',100,581+rise,105,'display',ink);
    text('four',100+prefix,581+rise,105,'italic',rust);
    text('tomorrow.”',100,695+rise,105,'display',ink,570);
  }
  if(stage===3)label(t,18.05,'04   /   History',['See both','versions.'],['Open History. Choose','the eye to compare the','original with the result.']);
  const screenshot=t<6.65?'ready':t<11.95?'speaking':t<18.05?'done':t<20.42?'history':'compare';
  const focus=stage===3?ui.targets.pair:ui.targets.field;
  const amount=stage===3?blend(t,20.63,21.58):blend(t,12.32,13.37)*(1-blend(t,15.8,16.7));
  // Keep the whole practice field or history pair, including its edges, in
  // frame. Use measured bounds so font or window changes don't chop a row.
  const viewWidth=lerp(ui.width,focus.w+48,amount);
  const zoom=ui.width/viewWidth;
  const left=amount*(focus.x-24);
  const top=amount*(stage===3?0:ui.targets.hero.y-18);
  const bottom=lerp(ui.height,focus.y+focus.h+18,amount);
  const shownH=scale*zoom*(bottom-top);
  const settle=(1-blend(t,3.18,3.88))*48;
  c.save(); c.translate(X+settle,Y+(panelH-shownH)/2);
  c.shadowColor='#6547233d';c.shadowBlur=54;c.shadowOffsetY=23;
  box(0,0,panel,shownH,24,'#fff'); c.shadowColor='transparent';
  c.strokeStyle='#50300c21';c.lineWidth=2;c.stroke();
  c.clip(); c.scale(scale*zoom,scale*zoom); c.translate(-left,-top);
  c.drawImage(pictures[screenshot],0,0,ui.width,ui.height);
  if(amount>.01) {
    c.save(); c.globalAlpha=amount*.92;
    box(focus.x-4,focus.y-4,focus.w+8,focus.h+8,14);
    c.strokeStyle='#ce7617';c.lineWidth=2;c.stroke();
    c.restore();
  }
  pointer(t,[588,483],point('start'),5.08,6.65,7.15);
  pointer(t,[821,495],point('stop'),10.93,11.95,12.28);
  pointer(t,[450,382],point('history'),16.8,18.05,18.35);
  pointer(t,[518,387],point('eye'),19.17,20.42,20.77);
  c.restore();
  for (let i=0;i<4;i++){
    const x=100+i*120;
    box(x,958,104,6,3,'#ded7c4');
    const stops=[3.28,6.65,11.95,18.05,25.37];
    const w=104*ramp(t,stops[i],stops[i+1]);
    if(w>1)box(x,958,w,6,3,'#b66e17');
  }
}
window.frame=(t,type)=>{
  c.save();
  if(t<3.3)landscape(t,false);
  else if(t<25.4) screen(t);
  else landscape(t-25.4,true);
  // A moving edge hides the cut between the illustrated scene and the app.
  for(const cut of [3.3,25.4]){
    if(Math.abs(t-cut)>.42)continue;
    const q=blend(t,cut-.42,cut+.42);
    const x=W/2+(q-.5)*2.08*W;
    c.save();c.translate(x,0);c.transform(1,0,-.09,1,0,0);
    c.fillStyle='#ffcd47';c.fillRect(-950,0,2080,H);
    c.fillStyle='#fff2c4';c.fillRect(-1010,0,1980,H);
    c.restore();
  }
  c.restore();
  return canvas.toDataURL(type,.96);
};
