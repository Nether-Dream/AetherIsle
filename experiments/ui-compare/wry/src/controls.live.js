// 只由 Rust 测试构建载入，在隔离的 WebView2 实例中触发实际页面控件。
window.addEventListener('load', async () => {
  const pause=()=>new Promise(resolve=>setTimeout(resolve,50));
  async function idle() { while (busy) await pause(); }
  function check(v,step) {if(!v) throw Error(step)}
  try {
    $('gear').click();
    check(!$('options').hidden,'open');
    $('photo').click();
    $('test').click();
    await idle();
    check($('result').textContent!=='尚未检测' && !$('result').textContent.includes('失败'),'model');
    $('close').click();
    buttons[1].click();
    $('history').scrollTop=3000;
    const y=$('history').scrollTop;
    buttons[0].click();buttons[1].click();
    check(y>0 && $('history').scrollTop===y && timer===null,'history');
    buttons[0].click();
    input.value='只回复这四个字：星图回声';
    send.click();await idle();
    check(input.value==='' && $('reply').textContent.includes('星澜'),'send');
    const output=$('reply').textContent;
    buttons[0].click();$('resume').click();await idle();
    check($('title').textContent==='本机对话' && output.length>0 && $('reply').textContent.includes('星图回声'),'recover');
    window.ipc.postMessage('smoke:ok');
  }catch(e){window.ipc.postMessage('smoke:'+e.message)}
});
