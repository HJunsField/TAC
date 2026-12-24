import {invoke} from '@tauri-apps/api/core';
const delay=(ms:number)=>new Promise<void>(r=>setTimeout(r,ms));
async function waitFor<T>(fn:()=>T|undefined|null|false,ms=15000):Promise<T>{const end=Date.now()+ms;while(Date.now()<end){let v=fn();if(v)return v as T;await delay(50)}throw Error('child UI timeout')}
export async function runChildTest(){
 let okay=false;try{
 const host=await waitFor(()=>document.querySelector<HTMLElement>('.terminal-host'));
 const info=await invoke<{id:string;font_size:number;terminal_appearance:import('./types').CapturedTerminalAppearance}>('child_info');
 const query=()=>{const d:{lineHeight?:number;cursorStyle?:string;cursorBlink?:boolean;contains?:boolean,childContains?:boolean;searchFixtureSelected?:boolean;font?:number;termBg?:string;termForeground?:string;pasteCancelled?:boolean}={};host.dispatchEvent(new CustomEvent('tac-g03-fixture-query',{detail:d}));return d};
 await waitFor(()=>query().contains);
 host.dispatchEvent(new CustomEvent('tac-g03-fixture-clipboard',{detail:'G03-PASTE-CANCEL'}));
 host.dispatchEvent(new KeyboardEvent('keydown',{key:'v',ctrlKey:true,shiftKey:true,bubbles:true,cancelable:true}));
 const paste=await waitFor(()=>document.querySelector<HTMLElement>('.paste-review-panel'));
 (paste.querySelector('.paste-review-cancel') as HTMLButtonElement).click();await waitFor(()=>!document.querySelector('.paste-review-panel'));if(query().pasteCancelled)throw Error('child cancelled clipboard sent bytes');
 await waitFor(()=>query().font===info.font_size&&query().lineHeight===info.terminal_appearance.lineHeight/100&&query().cursorStyle===info.terminal_appearance.cursorStyle&&query().cursorBlink===info.terminal_appearance.cursorBlink&&query().termBg===(info.terminal_appearance.palette?.background??'#10191d')&&query().termForeground===(info.terminal_appearance.palette?.foreground??'#e4f0ea'));
 host.dispatchEvent(new WheelEvent('wheel',{deltaY:-10,ctrlKey:true,bubbles:true,cancelable:true}));await waitFor(()=>query().font===Math.min(28,info.font_size+1));
 const search=await waitFor(()=>document.querySelector<HTMLButtonElement>('.terminal-find'));search.click();
 const field=await waitFor(()=>document.querySelector<HTMLInputElement>('.terminal-search-dock input'));
 Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value')!.set!.call(field,'G03-UI-echo');field.dispatchEvent(new Event('input',{bubbles:true}));
 await waitFor(()=>query().searchFixtureSelected);if(document.querySelectorAll('.terminal-find').length!==1)throw Error('duplicate search action');
 (document.querySelector('.terminal-search-close') as HTMLButtonElement).click();await waitFor(()=>!document.querySelector('.terminal-search-dock'));
 host.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-CHILD-echo'}));
 await waitFor(()=>query().childContains);
 
 const logs=await invoke<import('./sessionLogTypes').LogSession[]>('session_log_list');
 if(logs.length!==1||logs[0].id!==info.id)throw Error('child log ownership list');
 const logButton=await waitFor(()=>document.querySelector<HTMLButtonElement>('.session-log-viewer'));logButton.click();
 const logPanel=await waitFor(()=>document.querySelector<HTMLElement>('.session-log-panel'));
 await waitFor(()=>logPanel.querySelector<HTMLSelectElement>('select')?.value===info.id&&!logPanel.querySelector<HTMLButtonElement>('.session-log-toolbar .primary')?.disabled);
 (logPanel.querySelector('.session-log-toolbar .primary') as HTMLButtonElement).click();
 await waitFor(()=>logPanel.querySelector('.session-log-lines')?.textContent?.includes('G03-CHILD-echo'));
 if(!logPanel.querySelector('.session-log-lines')?.textContent?.includes('G03-UI-echo'))throw Error('child missing same session prior recording');
 logPanel.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));await waitFor(()=>!document.querySelector('.session-log-panel'));
 const supported=await invoke<{supported:boolean;locked:boolean;verified:boolean}>('child_lock_status');
 if(supported.supported){const lock=await waitFor(()=>document.querySelector<HTMLButtonElement>('.child-lock'));
 lock.click();await waitFor(()=>lock.getAttribute('aria-pressed')==='true');const actual=await invoke<{supported:boolean;locked:boolean;verified:boolean}>('child_lock_status');if(!actual.locked||!actual.verified||!await invoke<boolean>('child_debug_locked_messages'))throw Error('exact native locked child message/geometry verification failed');
 lock.click();await waitFor(()=>lock.getAttribute('aria-pressed')==='false');const restored=await invoke<{locked:boolean;verified:boolean}>('child_lock_status');if(restored.locked||!restored.verified)throw Error('native child style restoration failed');}
 if(!await invoke<boolean>('child_debug_geometry'))throw Error('native geometry mismatch');
 okay=true;
 }catch(e){console.error('child test failed',e)}
 finally{await invoke('child_debug_report',{success:okay});await delay(3500);await invoke('child_return')}
}
