// ND-Astralan · 加载真实页面脚本，只替换 WebView2 的消息出口。
'use strict';
const test=require('node:test'), assert=require('node:assert/strict');
const {readFileSync}=require('node:fs'), {join}=require('node:path'), vm=require('node:vm');
const {parseHTML}=require('../../../crates/app/tests/node_modules/linkedom');

function open(prefs={photo:true,remember:true,port:8081,offset:0}) {
  const html=readFileSync(join(__dirname,'src/index.html'),'utf8')
    .replace('__PREFS__',JSON.stringify(prefs)).replace('__WRITABLE__','true')
    .replace('__HISTORY__',Array.from({length:500},(_,i)=>String(i)).join('\n'))
    .replace('__BENCH__','false').replace('__INTERVAL__','50').replace('__IDLE__','4000');
  const {window,document}=parseHTML(html);
  const sent=[];
  const ctx={window,document,clearInterval,clearTimeout,setTimeout,performance,
    setInterval(){throw Error('手动阅读不应启动回放');}};
  window.ipc={postMessage:msg=>sent.push(msg)};
  const get=id=>document.getElementById(id);
  get('port').reportValidity=()=>true;
  vm.runInNewContext(document.querySelector('script:not([id])').textContent,ctx);
  return {ctx,document,sent,get,buttons:document.querySelectorAll('aside button:not(#resume)')};
}
test('设置、单次探测和端口变更',()=>{
  const {ctx,sent,get}=open();
  get('gear').click();
  assert.equal(get('options').hidden,false);
  get('test').click();
  assert.deepEqual(sent,['ask:detect']);
  ctx.showResult({kind:'model',name:'Qwen'});
  assert.equal(get('result').textContent,'Qwen');
  get('port').valueAsNumber=8082;
  get('port').onchange();
  assert.equal(get('options').hidden,false);
  assert.equal(get('result').textContent,'尚未检测');
  assert.ok(sent.some(x=>x.includes('"port":8082')));
  assert.equal(sent.at(-1),'reset');
});
test('阅读位置在手动切换与重启后恢复，关闭记忆则回到顶端',()=>{
  const first=open();
  first.buttons[1].click();
  assert.equal(first.get('history').childElementCount,500);
  first.get('history').scrollTop=7054;
  first.buttons[0].click();
  const prefs=JSON.parse(first.sent.find(msg=>msg.startsWith('prefs:')).slice(6));
  const next=open(prefs);
  next.buttons[1].click();
  assert.equal(next.get('history').scrollTop,7054);
  next.get('remember').checked=false;
  next.get('remember').onchange();
  next.buttons[0].click();
  next.buttons[1].click();
  assert.equal(next.get('history').scrollTop,0);
});
test('发送失败保留草稿，续聊使用会话记录且渲染纯文本',()=>{
  const {ctx,sent,get,document}=open();
  const input=document.querySelector('.compose input');
  input.value='输入一段中文';
  const send=()=>document.querySelector('form').onsubmit({preventDefault(){}});
  send();send();
  assert.deepEqual(sent,['ask:send:输入一段中文']);
  ctx.showResult({error:'连接失败'});
  assert.equal(input.value,'输入一段中文');
  assert.equal(input.disabled,false);
  get('resume').click();
  assert.equal(sent.at(-1),'ask:latest');
  ctx.showResult({kind:'history',text:'上一轮消息'});
  send();
  ctx.showResult({kind:'turn',text:'<img src=x>'});
  assert.equal(input.value,'');
  assert.match(get('reply').textContent,/上一轮消息.*输入一段中文.*<img/);
  assert.equal(get('reply').querySelector('img'),null);
});
test('页面重建恢复最新设置、阅读位置、草稿，不重置会话',()=>{
  const {ctx,document,get,sent}=open();
  const input=document.querySelector('.compose input');
  input.value='没有发出的草稿';
  input.dispatchEvent(new ctx.window.Event('input'));
  assert.deepEqual(sent,['draft:没有发出的草稿']);
  const prefs={remember:true,photo:false,offset:2784,port:8811};
  const screen={mode:1,chat:[],draft:input.value,pending:null};
  const next=open();
  next.ctx.restoreScreen({screen,prefs});
  assert.equal(next.get('history').scrollTop,2784);
  assert.equal(next.get('port').value,'8811');
  assert.equal(next.document.querySelector('.compose input').value,input.value);
  assert.deepEqual(next.sent,['flush']);
});
test('恢复未完成的请求时只等待，已有回答只显示一次',()=>{
  const {ctx,document,get,sent}=open();
  const prefs={remember:true,photo:true,offset:0,port:8081};
  const screen={mode:4,chat:[[null,'历史'],['第一轮','<b>原文</b>']],scroll:125,draft:'第二轮',pending:'send'};
  ctx.restoreScreen({screen,prefs});
  const input=document.querySelector('.compose input');
  assert.equal(input.disabled,true);
  assert.equal(get('reply').scrollTop,125);
  document.querySelector('form').onsubmit({preventDefault(){}});
  assert.deepEqual(sent,['flush']);
  ctx.showResult({kind:'turn',text:'新回复'});
  assert.equal(input.disabled,false);
  assert.equal(input.value,'');
  assert.equal(get('reply').textContent,'历史你　第一轮星澜　<b>原文</b>你　第二轮星澜　新回复');
  assert.equal(get('reply').querySelector('b'),null);
});
