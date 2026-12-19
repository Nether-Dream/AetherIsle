// ND-Astralan · 仅独立测试窗口使用。阶段由宿主实际收到的渲染进程退出次数决定。
async function testRecovery(stage) {
  function check(v,step){if(!v)throw Error(step)}
  async function waitFor(condition,step){
    for(let i=0;i<300;i++){
      if(condition())return;
      await new Promise(resolve=>setTimeout(resolve,50));
    }
    throw Error(step);
  }
  const draft='只回复这四个字：星图回声';
  async function gpuProcess(previous){
    await waitFor(()=>{
      if(window.gpuPid>0 && window.gpuPid!==previous)return true;
      notify('test-pid');
      return false;
    },'gpu-pid');
    return window.gpuPid;
  }
  function verify(){
    check(modeNow===1 && $('history').scrollTop===3000,'scroll');
    check(input.value===draft && !prefs.photo,'draft');
  }
  try {
    if(stage===0){
      $('gear').click();$('photo').click();$('close').click();
      buttons[1].click();$('history').scrollTop=3000;track();
      input.value=draft;input.dispatchEvent(new Event('input'));
      const original=await gpuProcess();
      notify('test-gpu');
      await waitFor(()=>window.gpuExited,'gpu-event');
      const replacement=await gpuProcess(original);
      notify('test-pids:'+original+' -> '+replacement);
      verify();
      notify('test-render');
    }else if(stage===1){
      verify();
      send.click();
      check(busy,'send');
      notify('test-render');
    }else{
      await waitFor(()=>!busy,'reply');
      check(input.value==='' && modeNow===4,'chat');
      check($('reply').textContent==='你　'+draft+'星澜　星图回声','turn');
      notify('smoke:ok');
    }
  }catch(e){notify('smoke:'+e.message)}
}
