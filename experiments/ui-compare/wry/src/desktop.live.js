// ND-Astralan · 在全新的测试目录打开真实桌面入口，验证配置、回复和页面恢复。
window.addEventListener('load', async ()=>{
 const el=id=>document.getElementById(id);
 const post=msg=>window.ipc.postMessage(msg);
 async function preview(name){
  await new Promise(resolve=>setTimeout(resolve,450));
  post('preview-'+name);
  await new Promise(resolve=>setTimeout(resolve,name==='chat'?2200:600));
 }
 async function until(test,name){
  for(let n=0;n<400;n++){
   if(test())return;
   await new Promise(resolve=>setTimeout(resolve,50));
  }
  throw Error(name+' '+(el('picker-status')?.textContent||''));
 }
 try{
  if(el('setup'))return;
  await until(()=>window.restoreDraft && !el('prompt').disabled,'boot');
  const input=el('prompt');
  if(window.checkReopen){
   await until(()=>el('session-title').textContent==='桌面验收','selected');
   if(input.value!=='' || !el('messages').querySelector('.assistant .message-body')?.textContent.includes('星图回声'))throw Error('resume');
   el('personal-settings').click();
   if(!el('ctrl-enter').checked)throw Error('preferences');
   post('check:ok');
   return;
  }
  if(location.hash){
   await until(()=>input.value==='恢复草稿' && !el('manage-session').disabled,'draft');
   if(!el('messages').querySelector('.assistant .message-body')?.textContent.includes('星图回声'))throw Error('history');
   el('manage-session').click();
   el('rename-title').value='桌面验收';
   el('rename-form').requestSubmit();
   await until(()=>el('session-title').textContent==='桌面验收','rename');
   el('close-manage').click();
   await preview('chat');
   // 在本地临时撑长页面来测滚动位置，不向模型发送长篇测试内容。
   for(let n=0;n<40;n++)el('messages').appendChild(document.createElement('p')).textContent='阅读位置';
   el('conversation-scroll').scrollTop=320;
   await new Promise(resolve=>setTimeout(resolve,500));
   post('check:ok');
   return;
  }
  if(el('model-name').textContent!=='选择模型')throw Error('offline');
  await preview('setup');
  input.value='先写草稿，不发送';
  input.dispatchEvent(new Event('input'));
  if(!el('send').disabled || el('open-sessions').disabled || el('new-session').disabled)throw Error('offline controls');
  el('model-name').click();
  await until(()=>el('provider-list').children.length>5,'providers');
  el('provider-filter').value='deepseek';el('provider-filter').dispatchEvent(new Event('input'));
  if(!el('provider-list').textContent.includes('DeepSeek'))throw Error('filter');
  el('provider-list').querySelector('button').click();
  if(!el('picker-status').textContent.includes('DEEPSEEK_API_KEY')||el('confirm-service').hidden)throw Error('cloud routing');
  el('provider-filter').value='';el('provider-filter').dispatchEvent(new Event('input'));
  el('provider-list').querySelector('button').click();
  const changePort=value=>{el('local-port').value=value;el('local-port').dispatchEvent(new Event('input'))};
  changePort('1');
  el('fetch-models').click();
  await until(()=>el('picker-status').textContent.includes('无法读取'),'offline port');
  el('picker-close').click();
  if(input.value!=='先写草稿，不发送'||!el('send').disabled)throw Error('draft lost');
  el('model-name').click();
  changePort('8081');
  el('fetch-models').click();
  await until(()=>el('model-list').querySelector('button'),'model list');
  el('model-list').querySelector('button').click();
  await preview('models');
  el('use-model').click();
  await until(()=>!el('model-picker').open,'connect');
  if(el('send').disabled || input.value!=='先写草稿，不发送')throw Error('lost after connect');
  input.value='';input.dispatchEvent(new Event('input'));
  await preview('welcome');
  el('personal-settings').click();
  el('probe-model').click();
  await until(()=>el('probe-result').textContent.includes('连接正常'),'probe');
  await preview('settings');
  el('ctrl-enter').click();el('save-preferences').click();
  await until(()=>!el('preferences').open,'save');
  input.value='只回复这四个字：星图回声';
  input.dispatchEvent(new Event('input'));
  el('send').click();
  await until(()=>location.hash && input.value==='' && !input.disabled,'submit');
  input.value='恢复草稿';input.dispatchEvent(new Event('input'));
  post('check-render');
 }catch(error){post('check:'+error.message)}
});
