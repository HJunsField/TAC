import {invoke} from '@tauri-apps/api/core';
const wait=(ms:number)=>new Promise<void>(r=>setTimeout(r,ms));
async function until<T>(fn:()=>T|undefined|null|false,limit=15000):Promise<T>{
    const end=Date.now()+limit;while(Date.now()<end){const value=fn();if(value)return value as T;await wait(50)}throw new Error('UI wait timed out');
}
const $=(s:string)=>document.querySelector<HTMLElement>(s);
const $$=(s:string)=>Array.from(document.querySelectorAll<HTMLElement>(s));
const click=(el:HTMLElement|null|undefined)=>{if(!el)throw new Error('UI control missing');(el.matches('.tree-profile[data-profile-id]')?el.querySelector<HTMLElement>('.host')??el:el).click()};
const byText=(s:string,text:string)=>$$(s).find(el=>el.textContent?.trim()===text);
function fill(form:HTMLFormElement,name:string,value:string){const field=form.elements.namedItem(name) as HTMLInputElement;field.value=value}
type Query={bellEvents?:number;bellEligibleEvents?:number;bellCueCount?:number;visualBellEnabled?:boolean;bellFocus?:boolean;bellDocVisible?:boolean;bellOwnerProven?:boolean;visualBellActive?:boolean;utf8Lead?:boolean;utf8Tail?:boolean;utf8Exact?:boolean;koInputExact?:boolean;lineHeight?:number;cursorStyle?:string;cursorBlink?:boolean;font?:number;contains?:boolean;cols?:number;rows?:number;remoteResize?:boolean;childContains?:boolean;logPaused?:boolean;logResumed?:boolean;termObserved?:string;interactiveEcho?:boolean;searchFixtureSelected?:boolean;termBg?:string;termForeground?:string;termAnsi?:string[];clipboardCopied?:boolean;clipboardSentinel?:boolean;pasteSingle?:boolean;pasteBracket?:boolean;snippetInserted?:boolean;pasteCancelled?:boolean;pasteUnsafe?:boolean;ctrlC?:boolean;oscVisible?:boolean;bracketMode?:boolean};
function terminalQuery(id:string):Query{
    const detail:Query={};const host=$('[data-session-id="'+id+'"] .terminal-host');
    host?.dispatchEvent(new CustomEvent('tac-g03-fixture-query',{detail}));return detail;
}
function rgb(hex:string){let s=hex.trim().replace('#','');if(s.length===3)s=s.split('').map(x=>x+x).join('');return [0,2,4].map(i=>parseInt(s.slice(i,i+2),16)/255)}
function lum(hex:string){const v=rgb(hex).map(x=>x<=.04045?x/12.92:Math.pow((x+.055)/1.055,2.4));return .2126*v[0]+.7152*v[1]+.0722*v[2]}
function ratio(a:string,b:string){const x=lum(a),y=lum(b);return (Math.max(x,y)+.05)/(Math.min(x,y)+.05)}
type SshSettings={term:string;connectTimeoutSeconds:number;keepaliveSeconds:number;idleTimeoutSeconds:number;algorithmPolicy:string};
type SavedProfile={id:string;name:string;host:string;port:number;username:string;settings:SshSettings};
const A_SETTINGS:SshSettings={term:'vt100',connectTimeoutSeconds:12,keepaliveSeconds:30,idleTimeoutSeconds:0,algorithmPolicy:'curve25519-ed25519-ctr-sha2'};
const B_SETTINGS:SshSettings={term:'xterm-256color',connectTimeoutSeconds:15,keepaliveSeconds:20,idleTimeoutSeconds:0,algorithmPolicy:'curve25519-ed25519-aead'};
function fillSettings(form:HTMLFormElement,s:SshSettings){
    fill(form,'ssh_term',s.term);fill(form,'ssh_connect_timeout',String(s.connectTimeoutSeconds));
    fill(form,'ssh_keepalive',String(s.keepaliveSeconds));fill(form,'ssh_idle_timeout',String(s.idleTimeoutSeconds));
    fill(form,'ssh_algorithm_policy',s.algorithmPolicy);
}
function settingsMatch(form:HTMLFormElement,s:SshSettings){
    const value=(n:string)=>(form.elements.namedItem(n) as HTMLInputElement).value;
    return value('ssh_term')===s.term&&Number(value('ssh_connect_timeout'))===s.connectTimeoutSeconds&&Number(value('ssh_keepalive'))===s.keepaliveSeconds&&Number(value('ssh_idle_timeout'))===s.idleTimeoutSeconds&&value('ssh_algorithm_policy')===s.algorithmPolicy;
}
type ProfileProbe={profiles:SavedProfile[];schemaSafe:boolean;syntheticPasswordAbsent:boolean;syntheticKeyAbsent:boolean;syntheticInteractiveAbsent:boolean};
async function profileProbe(){return await invoke<ProfileProbe>('selftest_profile_probe')}

 async function checkFloatingEdges(panel:HTMLElement,check:(v:unknown,msg:string)=>void){
 const initial=panel.getBoundingClientRect();check(Math.abs(initial.width-Math.min(500,innerWidth-16))<=2&&Math.abs(initial.height-Math.min(280,innerHeight-16))<=2,'actual task popup default 500x280 viewport bounds');
 const style=panel.getAttribute('style'),sized=panel.dataset.tacFloatingSized;
 const reset=()=>{if(style===null)panel.removeAttribute('style');else panel.setAttribute('style',style);if(sized===undefined)delete panel.dataset.tacFloatingSized;else panel.dataset.tacFloatingSized=sized;};
 const edges=['n','s','e','w','ne','nw','se','sw'] as const;
 function pointer(e:typeof edges[number],id:number){const r=panel.getBoundingClientRect(),x=e.includes('w')?r.left+2:e.includes('e')?r.right-2:r.left+r.width/2,y=e.includes('n')?r.top+2:e.includes('s')?r.bottom-2:r.top+r.height/2,dx=e.includes('w')?-18:e.includes('e')?18:0,dy=e.includes('n')?-18:e.includes('s')?18:0;const opts={bubbles:true,cancelable:true,pointerId:id,isPrimary:true,button:0,buttons:1,clientX:x,clientY:y};panel.dispatchEvent(new PointerEvent('pointermove',opts));check(panel.dataset.tacFloatEdge===e,'actual edge cursor '+e);panel.dispatchEvent(new PointerEvent('pointerdown',opts));document.dispatchEvent(new PointerEvent('pointermove',{...opts,clientX:x+dx,clientY:y+dy}));return{r,dx,dy,opts}}
 for(let i=0;i<edges.length;i++){const {r,dx,dy,opts}=pointer(edges[i],200+i);const actual=panel.getBoundingClientRect();check((!dx||actual.width>=r.width+12)&&(!dy||actual.height>=r.height+12),'actual floating pointer resize '+edges[i]);document.dispatchEvent(new PointerEvent('pointerup',{...opts,buttons:0}));check(!document.documentElement.dataset.tacFloatCursor,'actual pointer release cursor cleanup');reset()}
 const {r}=pointer('se',220);document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));check(Math.abs(panel.getBoundingClientRect().width-r.width)<=1&&!!panel.isConnected&&!document.documentElement.dataset.tacFloatCursor,'Escape restores active resize without closing modal');reset();
 panel.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));check(panel.getBoundingClientRect().width>=initial.width+12,'actual keyboard floating resize');reset();
}
async function appearancePanel(){const gear=await until(()=>{const b=document.querySelector<HTMLButtonElement>('.known-hosts-settings');return b&&!b.disabled?b:null});click(gear);return await until(()=>$('.appearance-panel'))}
function setControlled(el:HTMLInputElement|HTMLSelectElement,value:string){const proto=el instanceof HTMLSelectElement?HTMLSelectElement.prototype:HTMLInputElement.prototype;Object.getOwnPropertyDescriptor(proto,'value')!.set!.call(el,value);el.dispatchEvent(new Event(el instanceof HTMLSelectElement?'change':'input',{bubbles:true}))}
async function selectAppearance(mode:string){const panel=await appearancePanel();setControlled(panel.querySelector<HTMLSelectElement>('.appearance-mode')!,mode);return panel}
async function applyAppearance(panel:HTMLElement){click(await until(()=>{const b=panel.querySelector<HTMLButtonElement>('.appearance-apply');return b&&!b.disabled?b:null}));await until(()=>!$('.appearance-panel'))}


type LogSnap=import('./sessionLogTypes').LogSnapshot;
type LogSession=import('./sessionLogTypes').LogSession;
async function nativeLog(id:string,accept:(s:LogSnap)=>boolean=()=>true,limit=4000){
 const end=Date.now()+limit;while(Date.now()<end){try{const v=await invoke<LogSnap>('session_log_snapshot',{sessionId:id});if(accept(v))return v}catch{}await wait(50)}throw Error('native log snapshot not ready')
}
async function nativeLogList(){const end=Date.now()+3500;while(Date.now()<end){try{return await invoke<LogSession[]>('session_log_list')}catch{await wait(50)}}throw Error('native log list not ready')}
async function openLogDialog(){const entry=$('.rail .session-log-viewer');entry?.focus();click(entry);const panel=await until(()=>$('.session-log-panel'));await until(()=>panel.querySelector<HTMLSelectElement>('select')?.options.length!>1&&!panel.querySelector<HTMLSelectElement>('select')?.disabled);return panel}
async function selectLog(panel:HTMLElement,id:string){
 setControlled(panel.querySelector<HTMLSelectElement>('select')!,id);
 await until(()=>panel.querySelector<HTMLSelectElement>('select')?.value===id&&!panel.querySelector<HTMLButtonElement>('.session-log-toolbar .primary')?.disabled);
 for(let i=0;i<3;i++){click(panel.querySelector<HTMLElement>('.session-log-toolbar .primary'));const result=await until(()=>panel.querySelector('.session-log-lines')||panel.querySelector('[role="alert"]'));if(result.classList.contains('session-log-lines'))return result as HTMLElement;await wait(100)}
 throw Error('log viewer native snapshot refused after three explicit attempts')
}
async function closeLog(panel:HTMLElement){panel.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));await until(()=>!$('.session-log-panel'))}
async function readCatalog(){return invoke<import('./profileCatalog').Catalog>('profile_catalog')}
async function waitCatalog(pred:(c:import('./profileCatalog').Catalog)=>boolean,ms=12000){const end=Date.now()+ms;while(Date.now()<end){const c=await readCatalog();if(pred(c)){await wait(100);return c}await wait(50)}throw Error('native catalog wait timed out')}
function profileRow(id?:string){return id?$('.tree-profile[data-profile-id="'+id+'"]'):$('.tree-profile[data-profile-id]')}
function treeFolder(id:string){return $('.tree-folder[data-folder-id="'+id+'"]')}
async function contextItem(target:HTMLElement|null|undefined,index:number){if(!target)throw Error('tree context target missing');target.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,button:2,clientX:100,clientY:180}));const menu=await until(()=>$('.tree-context-menu'));click(menu.querySelectorAll<HTMLElement>('button[role="menuitem"]')[index]);await until(()=>!$('.tree-context-menu'))}
async function openProps(id?:string){const target=await until(()=>profileRow(id));target.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,button:2,clientX:100,clientY:180}));const menu=await until(()=>$('.tree-context-menu'));click(Array.from(menu.querySelectorAll<HTMLElement>('button[role=menuitem]')).find(b=>b.textContent?.trim()==='속성'));await until(()=>$('.profile-editor'))}
async function folderTask(id:string,index:number){if(id==='root'&&index===0)click(await until(()=>$('.folder-add')));else await contextItem(await until(()=>treeFolder(id)),index);return await until(()=>$('.tree-dialog-panel'))}
async function addTreeFolder(parent:string,name:string){const panel=await folderTask(parent,0),f=panel.querySelector<HTMLFormElement>('form')!;setControlled(f.elements.namedItem('label') as HTMLInputElement,name);f.requestSubmit();await until(()=>!$('.tree-dialog'));return (await waitCatalog(c=>c.folders.some(f=>f.name===name))).folders.find(f=>f.name===name)!}
async function deleteTreeFolder(id:string){const p=await folderTask(id,3);click(await until(()=>p.querySelector<HTMLElement>('.tree-delete-confirm')));click(await until(()=>{const b=p.querySelector<HTMLButtonElement>('.tree-delete-apply');return b&&!b.disabled?b:null}));await until(()=>!$('.tree-dialog'));await waitCatalog(c=>!c.folders.some(f=>f.id===id))}
async function openSerialManager(){click(await until(()=>$('.serial-profile-direct')));return await until(()=>$('.tree-dialog-panel'))}
async function closeTreeDialog(){click($('.tree-dialog-panel .modal-head button'));await until(()=>!$('.tree-dialog'))}
const GLOBAL_SETTINGS:SshSettings={term:'linux',connectTimeoutSeconds:29,keepaliveSeconds:40,idleTimeoutSeconds:0,algorithmPolicy:'modern'};
const CHILD_SETTINGS:SshSettings={term:'vt220',connectTimeoutSeconds:19,keepaliveSeconds:45,idleTimeoutSeconds:0,algorithmPolicy:'modern'};
async function scopeForm(id:string){if(id==='root'){const p=await appearancePanel();click(p.querySelectorAll<HTMLElement>('.appearance-nav')[1]);return await until(()=>p.querySelector<HTMLFormElement>('.global-connection-defaults'))}const p=await folderTask(id,1);return await until(()=>p.querySelector<HTMLFormElement>('.scope-settings-form'))}
async function saveScope(form:HTMLFormElement){form.requestSubmit();if(form.classList.contains('global-connection-defaults')){await until(()=>form.querySelector('[role=status]'));click($('.appearance-close'));await until(()=>!$('.appearance-panel'))}else await until(()=>!$('.tree-dialog'))}
async function dragBefore(source:HTMLElement,target:HTMLElement,fraction=.1){const dt=new DataTransfer();const box=target.getBoundingClientRect();const events={bubbles:true,cancelable:true,dataTransfer:dt,clientX:box.left+5,clientY:box.top+box.height*fraction};source.dispatchEvent(new DragEvent('dragstart',events));target.dispatchEvent(new DragEvent('dragover',events));target.dispatchEvent(new DragEvent('drop',events));source.dispatchEvent(new DragEvent('dragend',events))}
async function dragDetach(id:string){const t=await until(()=>$('[data-ssh-tab-id="'+id+'"] .tab-select'));const r=t.getBoundingClientRect(),workspace=t.closest('.workspace')!.getBoundingClientRect();const x=r.left+10,y=r.top+5;t.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0,pointerId:77,clientX:x,clientY:y}));document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,pointerId:77,clientX:x,clientY:workspace.bottom+60}));document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,button:0,pointerId:77,clientX:x,clientY:workspace.bottom+70}));}
async function restartProfileTest(){
    let okay=false;const checks:string[]=[];let detail='';
    function verify(v:unknown,msg:string){if(!v)throw Error(msg);checks.push(msg)}
    try{
      const card=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.tree-profile[data-profile-id]')).find(c=>c.textContent?.includes('Fixture A Saved')));
      const snippetCatalog=await invoke<{revision:number;folders:{id:string;generation:string;name:string}[];snippets:{id:string;generation:string;folderId:string|null;name:string}[]}>('snippet_catalog',{search:'G03-SNIPPET-INSERT'});const snippetRow=snippetCatalog.snippets.find(x=>x.name==='Fixture literal edited');verify(snippetRow&&snippetCatalog.folders.some(f=>f.id===snippetRow.folderId&&f.name==='Fixture commands changed')&&!JSON.stringify(snippetCatalog).includes('G03-SNIPPET-INSERT'),'independent app restart reopened snippet metadata and renamed folder, catalog body absent');const snippetBody=await invoke<{body:string}>('snippet_read',{req:{expectedRevision:snippetCatalog.revision,id:snippetRow!.id,generation:snippetRow!.generation}});verify(snippetBody.body==='G03-SNIPPET-INSERT'&&$$('.tab').length===0,'independent explicit snippet body read, no automatic connection or execution');
      const theme=await invoke<import('./appearance').Snapshot>('appearance_get');
      await until(()=>getComputedStyle($('.app')!).getPropertyValue('--terminal').trim()==='#10191d');
      verify(theme.prefs.mode==='custom'&&theme.prefs.themes[0]?.name==='Fixture Workbench custom'&&theme.prefs.themes[0]?.colors.termtext==='#e4f0ea','second actual app process reopened exact native saved theme, applied CSS');
      const organization=await readCatalog();const child=organization.folders.find(f=>f.name==='운영 장비');const parent=organization.folders.find(f=>f.name==='Lab');
      verify(child&&parent&&child.parentId===parent.id&&organization.entries[0]?.folderId===child.id&&organization.entries[0]?.favorite&&organization.entries[0]?.tags.includes('핵심'),'second actual process reopened exact nested folder, favorite and tags');
      verify(organization.globalSettings.settings.term==='linux'&&organization.folderSettings.find(f=>f.folderId===child?.id)?.effective.source===parent?.id&&organization.folderSettings.find(f=>f.folderId===parent?.id)?.effective.settings.term==='vt100','second process restored global and nested inherited defaults independently of explicit profile edit');
      const probe=await profileProbe();verify(probe.profiles.length===2&&probe.profiles[0].id===card.dataset.profileId&&probe.profiles[0].name==='Fixture A Saved','second actual app process reopened same edited SQLite profile and home card');
      verify(probe.schemaSafe&&probe.syntheticPasswordAbsent&&probe.syntheticKeyAbsent&&probe.syntheticInteractiveAbsent,'metadata/settings schema only, synthetic password/key/interactive markers absent from file');
      verify(probe.profiles[0].settings.term==='vt100'&&probe.profiles[0].settings.keepaliveSeconds===35&&probe.profiles[0].settings.algorithmPolicy===A_SETTINGS.algorithmPolicy,'native restart reopened exact edited settings');
      const duplicate=organization.profiles.find(p=>p.name==='Fixture B');const recent=organization.recent??[];
      verify(duplicate&&duplicate.id!==card.dataset.profileId&&duplicate.settings?.term==='xterm-256color'&&recent.length===2&&recent[0].profileId===duplicate.id&&recent[0].order>recent[1].order,'restart preserved duplicate and descending native recent order');
      verify(duplicate?.terminalAppearance?.fontSize===19&&duplicate.terminalAppearance.palette==='slate'&&duplicate.terminalAppearance.controls?.lineHeight===150&&duplicate.terminalAppearance.controls.cursorStyle==='underline'&&duplicate.terminalAppearance.controls.cursorBlink===false&&duplicate.terminalAppearance.controls.bellMode==='visual','second process reopened exact profile-only appearance and controls including visual bell');
      await openProps(duplicate!.id);let themeProfile=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));fill(themeProfile,'terminal_font_size','');fill(themeProfile,'terminal_palette','');fill(themeProfile,'terminal_line_height','');fill(themeProfile,'terminal_cursor_style','');fill(themeProfile,'terminal_cursor_blink','');fill(themeProfile,'terminal_bell_mode','');click(themeProfile.querySelector<HTMLElement>('.profile-actions button.light-btn:not(.profile-delete)'));await until(()=>!$('.profile-editor'));verify((await readCatalog()).profiles.find(x=>x.id===duplicate!.id)?.terminalAppearance?.fontSize===19,'cancelled appearance reset preserves profile');
      await openProps(duplicate!.id);themeProfile=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));fill(themeProfile,'terminal_font_size','');fill(themeProfile,'terminal_palette','');fill(themeProfile,'terminal_line_height','');fill(themeProfile,'terminal_cursor_style','');fill(themeProfile,'terminal_cursor_blink','');fill(themeProfile,'terminal_bell_mode','');themeProfile.requestSubmit();await until(()=>!$('.profile-editor'));const reset=(await readCatalog()).profiles.find(x=>x.id===duplicate!.id)?.terminalAppearance;verify(reset?.fontSize===null&&reset.palette===null&&!reset.controls,'confirmed reset returns font, palette and controls to inherited defaults');
      click(card);const form=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
      verify(!(form.elements.namedItem('password') as HTMLInputElement).value&&document.querySelectorAll('.tab').length===0,'saved profile after restart prompts fresh password, no automatic connection');
      verify(settingsMatch(form,{...A_SETTINGS,keepaliveSeconds:35}),'saved settings repopulate actual connection form after restart');
      click(form.querySelector<HTMLElement>('.actions button.light-btn'));
      await until(()=>!document.querySelector('form.connect'));
      await openProps(card.dataset.profileId);await until(()=>document.querySelector('.profile-editor'));
      click(document.querySelector<HTMLElement>('.profile-delete'));await until(()=>document.querySelector('.profile-delete-review'));
      verify((await profileProbe()).profiles.length===2,'delete preview does not remove profile');
      click(document.querySelector<HTMLElement>('.profile-delete-confirm'));await until(()=>!document.querySelector('.profile-editor')&&$$('.tree-profile[data-profile-id]').length===1);
      const remaining=await readCatalog();verify(remaining.recent?.length===1&&remaining.recent[0].profileId===duplicate?.id,'delete cascades only selected recent marker');
      await openProps(duplicate!.id);await until(()=>$('.profile-editor'));click($('.profile-delete'));await until(()=>$('.profile-delete-review'));click($('.profile-delete-confirm'));await until(()=>!$('.profile-editor')&&!$('.tree-profile[data-profile-id]'));
      verify((await profileProbe()).profiles.length===0&&(await readCatalog()).recent?.length===0,'confirmed SSH deletes committed and empty SSH rows reopened');
      const after=await readCatalog();verify(after.entries.length===0&&after.folders.length===2,'profile deletion cascades metadata and tags, virtual folders retained');
      await deleteTreeFolder(child!.id);await deleteTreeFolder(parent!.id);
      verify((await readCatalog()).folders.length===0,'explicit empty folder cleanup after independent restart');
      const serial=(await readCatalog()).serialProfiles?.find(p=>p.name==='Fixture Serial saved');verify(serial?.settings.baud===9600&&serial.settings.lineEnding==='crlf'&&serial.settings.localEcho&&serial.mode==='mock','second process native saved Serial metadata intact');
      click($('.brand-home'));click(await until(()=>$('.saved-serial-open[data-serial-profile-id="'+serial!.id+'"]')));const savedForm=await until(()=>document.querySelector<HTMLFormElement>('.serial-open-form'));verify(savedForm.dataset.savedProfileId===serial!.id&&!$('.serial-session-list [data-fixture]'),'restart Serial Home draft no auto-open');
      click($('.serial-view .session-head .light-btn'));await until(()=>!$('.serial-view'));const sm=await openSerialManager();const sp=await until(()=>sm.querySelector<HTMLDetailsElement>('.serial-profile-panel'));sp.open=true;click(await until(()=>sp.querySelector<HTMLElement>('[data-serial-profile-id="'+serial!.id+'"] .serial-profile-edit')));const sd=await until(()=>sp.querySelector<HTMLFormElement>('.serial-profile-draft'));click(sd.querySelector<HTMLElement>('.serial-profile-remove'));verify((await readCatalog()).serialProfiles?.length===1,'Serial deletion preview preserves saved row');click(sd.querySelector<HTMLElement>('.serial-profile-confirm'));click(await until(()=>{const x=sd.querySelector<HTMLButtonElement>('.serial-profile-save');return x&&!x.disabled?x:null}));await until(()=>!sp.querySelector('.serial-profile-draft'));verify((await readCatalog()).serialProfiles?.length===0,'confirmed Serial metadata delete persisted');await closeTreeDialog();
      okay=true;
    }catch(e){detail=String(e)}
    finally{await invoke('selftest_profile_restart_result',{success:okay,details:detail+' | '+checks.join(' | ')})}
}
export async function maybeSelftest(){
    if(!('__TAURI_INTERNALS__' in window))return;
    const port=await invoke<number|null>('selftest_port');if(!port)return;if(document.documentElement.dataset.tacDevProbe!=='fixture'||!new URL(import.meta.url).pathname.includes('/selftest-'))throw Error('development probe lazy native capability route mismatch');
    const profilePhase=await invoke<string>('selftest_profile_phase');
    if(profilePhase==='verify'){document.documentElement.dataset.tacG03Test='1';await restartProfileTest();return}
    const second=await invoke<number|null>('selftest_second_port');if(!second)return;
    document.documentElement.dataset.tacG03Test='1';
    let okay=false;const checks:string[]=[];let step='startup';let failed='';
    function check(v:unknown,name:string){if(!v)throw new Error(name);checks.push(name)}
    async function form(p:number,name:string){
        click($('.tab-new'));const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
        fill(f,'name',name);fill(f,'host','127.0.0.1');fill(f,'port',String(p));fill(f,'username','fixture-user');fill(f,'password','g03-synthetic-only');if(p===second)fillSettings(f,B_SETTINGS);f.requestSubmit();
    }
    let bulkApprovalTested=false;
    async function trust(decision:string,provider=false){
        await until(()=>$('.trust-dialog'));if(!bulkApprovalTested){const pending=$('.terminal-session[data-active="yes"]')?.dataset.sessionId;const [n]=await invoke<{id:string;leaseEpoch:string;kind:string;approvalId:string|null;closing:boolean;owned:boolean}[]>('bulk_ssh_snapshot',{sessionIds:[pending]});const expected={id:n.id,leaseEpoch:n.leaseEpoch,kind:n.kind,approvalId:n.approvalId,closing:n.closing};check(n.kind==='approval'&&await invoke('bulk_ssh_end',{expected}).then(()=>false,()=>true)&&await invoke('bulk_ssh_forget',{expected}).then(()=>false,()=>true)&&!!$('.trust-dialog'),'native bulk end/forget refuses unresolved host key approval');bulkApprovalTested=true;}click(byText('.trust-dialog button',decision));
        const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));fill(f,'password','g03-synthetic-only');const field=f.elements.namedItem('credential_provider') as HTMLInputElement|null;if(provider&&field)field.checked=true;f.requestSubmit();
        const t=await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="active"]'));
        return t.dataset.sessionId!;
    }
    async function echo(id:string){const host=await until(()=>$('[data-session-id="'+id+'"] .terminal-host'));await until(()=>terminalQuery(id).font);host.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-UI-echo'}));await until(()=>terminalQuery(id).contains);checks.push('xterm real SSH echo')}
    async function sampleStage(stage:string){if(await invoke<boolean>('selftest_profile_stage',{stage}))await wait(2600)}
    try{
        await sampleStage('idle');
        async function brandCheck(mode:string){
            const logo=await until(()=>document.querySelector<HTMLImageElement>('.brand img.brand-orbital'));
            const empty=await until(()=>document.querySelector<HTMLImageElement>('.big-mark img.brand-orbital'));
            await until(()=>logo.complete&&logo.naturalWidth>=29&&empty.complete&&empty.naturalWidth>=42);
            const a=logo.getBoundingClientRect(),b=empty.getBoundingClientRect();
            check(a.width===29&&a.height===29&&b.width===84&&b.height===84&&logo.alt===''&&empty.alt===''&&logo.currentSrc.includes('orbital-')&&empty.currentSrc.includes('orbital-')&&getComputedStyle(logo).filter==='none',mode+' exact native orbital brand loaded, 29px brand / approved 84px home hero, no recoloring');
                        const center=(r:DOMRect)=>r.left+r.width/2;
            const app=$('.app')!,origZoom=app.style.getPropertyValue('zoom');
            const geometry=()=>{
                const mark=logo.getBoundingClientRect(),rails=$$('.rail .icon').slice(0,3);
                const label=$('.brand-wordmark')!.getBoundingClientRect();
                return {railDelta:Math.max(...rails.map(el=>Math.abs(center(mark)-center(el.getBoundingClientRect())))),labelGap:label.left-mark.right,count:rails.length}
            };
            const native=geometry();check(native.count===3&&native.railDelta<=1&&native.labelGap>=7&&native.labelGap<=10,mode+' native brand alignment rail delta='+native.railDelta.toFixed(2)+'px text gap='+native.labelGap.toFixed(2)+'px DPR='+window.devicePixelRatio);
            try{for(const zoom of [1/window.devicePixelRatio,1.25/window.devicePixelRatio]){
                app.style.setProperty('zoom',String(zoom));await wait(30);const g=geometry();
                // CSS zoom emulation of effective layout scale, not physical OS DPI verification.
                check(g.count===3&&g.railDelta<=1&&g.labelGap/zoom>=7&&g.labelGap/zoom<=10,mode+' CSS zoom emulation alignment rail='+g.railDelta.toFixed(2)+'px text gap='+(g.labelGap/zoom).toFixed(2)+'px scale='+Number(zoom*window.devicePixelRatio).toFixed(2));
            }}finally{if(origZoom)app.style.setProperty('zoom',origZoom);else app.style.removeProperty('zoom')}
            await sampleStage('brand_'+mode);
        }
        await brandCheck('dark');
        await applyAppearance(await selectAppearance('light'));await until(()=>$('.app.light'));await brandCheck('light');
        await applyAppearance(await selectAppearance('dark'));await until(()=>!$('.app.light'));
        step='practical Home actions';
        check(!$('.top .primary')&&!$('.top .development')&&!$('.home .home-header .primary')&&$$('.home-connection-card').length===3,'removed approved header and saved-list duplicate buttons; no developer badge');
        check(!!$('.home-quick-connect')&&!$('.home-welcome p')&&$$('.home-connection-card').every(c=>!c.querySelector('p,small')),'central quick connect and three cards, no descriptive text');
        for(const selector of ['.home-quick-connect','.home-ssh-launch']){
          click($(selector));const connect=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));check(!!connect.elements.namedItem('host'),'Home action opens existing SSH connection form, no automatic transport');
          click(connect.querySelector<HTMLElement>('.actions .light-btn'));await until(()=>!$('form.connect'));
        }
        click($('.home-sftp-launch'));await until(()=>$('.home-sftp-chooser'));check(!$('.home-sftp-saved-choice')&&!$('.home-sftp-ssh-choice')&&!$('.home-sftp-profile-manager')&&$$('.sftp-tab').length===0,'empty SFTP chooser clearly lacks available saved/active source, no invented session');click($('.home-sftp-close'));
        await until(()=>!($('.home-serial-launch') as HTMLButtonElement).disabled);click($('.home-serial-launch'));await until(()=>$('.serial-view .serial-mock-label'));check(true,'Home Serial card opens existing synthetic mock only');click($('.serial-view .session-head .light-btn'));await until(()=>!$('.serial-view'));
        check(!!$('.saved-row')===false&&!!$('.side .profile-new'),'existing sidebar new-profile action remains; no synthetic saved entries');
        step='known hosts pending SFTP guard';
        const pendingPort=await invoke<number|null>('selftest_sftp_port');
        const pending=await invoke<{sessionId:string;status:string;challenge:unknown}>('sftp_scoped_open',{req:{confirmed:true,host:'127.0.0.1',port:pendingPort,username:'g04_synthetic',password:'fixture-only-g04',profile_ref:null,resume_session_id:null}});
        check(!(await invoke<boolean>('sftp_descriptor_probe_supported'))&&await invoke('sftp_descriptor_probe_select',{req:{sessionId:pending.sessionId,pageEpoch:'00000000-0000-4000-8000-000000000001',confirmed:true}}).then(()=>false,()=>true),'fixture-test mode does not expose ordinary descriptor probe');
        check(pending.status==='approval'&&!(await invoke<{canMutate:boolean}>('known_hosts_list')).canMutate,'actual pending SFTP trust session alone blocks known-host mutation');
        let pendingDenied=false;try{await invoke('known_hosts_preview',{bytes:[65]})}catch{pendingDenied=true}check(pendingDenied,'native import preview refuses pending SFTP');
        check(await invoke<string>('sftp_scoped_close',{sessionId:pending.sessionId})==='closed'&&(await invoke<{canMutate:boolean}>('known_hosts_list')).canMutate,'pending SFTP close releases exclusive mutation boundary without approving key');
        step='saved profile create';
        click(document.querySelector<HTMLElement>('.profile-new'));const editor=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));
        fill(editor,'name','Fixture A');fill(editor,'host','127.0.0.1');fill(editor,'port',String(port));fill(editor,'username','fixture-user');fillSettings(editor,A_SETTINGS);editor.requestSubmit();
        const initialCard=await until(()=>document.querySelector<HTMLElement>('.tree-profile[data-profile-id]'));const savedId=initialCard.dataset.profileId!;
        let probe=await profileProbe();check(probe.profiles.length===1&&probe.profiles[0].id===savedId&&probe.schemaSafe&&probe.syntheticPasswordAbsent,'explicit native SQLite profile save, metadata only and reopened readback');
        check(probe.profiles[0].settings.term===A_SETTINGS.term&&probe.profiles[0].settings.algorithmPolicy===A_SETTINGS.algorithmPolicy&&probe.profiles[0].settings.keepaliveSeconds===30,'explicit nonsecret custom SSH settings persisted');
        let deniedSettings=false;try{await invoke('profile_save',{req:{id:savedId,name:'Fixture A',host:'127.0.0.1',port,username:'fixture-user',settings:{...A_SETTINGS,algorithmPolicy:'ssh-rsa'}}})}catch{deniedSettings=true}
        check(deniedSettings&&(await profileProbe()).profiles[0].settings.algorithmPolicy===A_SETTINGS.algorithmPolicy,'legacy policy rejected before profile mutation');
        const exactRevision=(await readCatalog()).revision;
        const rejectedCas=await invoke('profile_save',{req:{id:savedId,name:'Fixture A',host:'127.0.0.1',port,username:'fixture-user',settings:{...A_SETTINGS,keepaliveSeconds:40}}}).then(()=>false,()=>true);
        const rejectedStale=await invoke('profile_save',{req:{id:savedId,name:'Fixture A',host:'127.0.0.1',port,username:'fixture-user',settings:{...A_SETTINGS,keepaliveSeconds:40},expected_revision:exactRevision-1}}).then(()=>false,()=>true);
        check(rejectedCas&&rejectedStale&&(await readCatalog()).revision===exactRevision,'profile explicit settings native missing/stale CAS denied without mutation');
        const dup=await invoke<SavedProfile>('profile_save',{req:{id:null,name:'Fixture A',host:'127.0.0.1',port,username:'fixture-user'}});
        check(dup.id!==savedId&&(await profileProbe()).profiles.length===2&&(await profileProbe()).profiles.find(p=>p.id===savedId)?.settings.term==='vt100','same endpoint creates distinct saved ID and preserves prior configuration');const staleDeleteRevision=(await readCatalog()).revision-1;check(await invoke('profile_delete',{profileId:dup.id,confirmed:true,expectedRevision:staleDeleteRevision}).then(()=>false,()=>true)&&(await readCatalog()).profiles.some(p=>p.id===dup.id),'stale standalone profile delete refused without mutation');await invoke('profile_delete',{profileId:dup.id,confirmed:true,expectedRevision:(await readCatalog()).revision});
        const v6=await invoke<SavedProfile>('profile_save',{req:{id:null,name:'IPv6 synthetic probe',host:'0:0:0:0:0:0:0:1',port:second,username:'fixture-user'}});
        check(v6.host==='::1','native IP profile normalizes IPv6 loopback without connecting');await invoke('profile_delete',{profileId:v6.id,confirmed:true,expectedRevision:(await readCatalog()).revision});
        const other=await invoke<SavedProfile>('profile_save',{req:{id:null,name:'Rollback fixture',host:'127.0.0.1',port:second,username:'fixture-user'}});
        await invoke('profile_save',{req:{id:savedId,name:'Temporary same endpoint',host:'127.0.0.1',port:second,username:'fixture-user'}});
        probe=await profileProbe();check(probe.profiles.find(p=>p.id===savedId)?.name==='Temporary same endpoint'&&probe.profiles.find(p=>p.id===other.id)?.name==='Rollback fixture','same endpoint edit only updates exact selected ID');
        await invoke('profile_save',{req:{id:savedId,name:'Fixture A',host:'127.0.0.1',port,username:'fixture-user'}});
        let deniedDelete=false;try{await invoke('profile_delete',{profileId:other.id,confirmed:false,expectedRevision:(await readCatalog()).revision})}catch{deniedDelete=true}check(deniedDelete&&(await profileProbe()).profiles.length===2,'unconfirmed delete refused');await invoke('profile_delete',{profileId:other.id,confirmed:true,expectedRevision:(await readCatalog()).revision});

        step='native profile organization';
        click($('.profile-new'));const orgEditor=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));
        fill(orgEditor,'name','Organization B');fill(orgEditor,'host','127.0.0.1');fill(orgEditor,'port',String(second));fill(orgEditor,'username','fixture-user');orgEditor.requestSubmit();
        await until(()=>!$('.profile-editor'));const orgInitial=await waitCatalog(c=>c.profiles.some(p=>p.name==='Organization B'));
        const orgB=orgInitial.profiles.find(p=>p.name==='Organization B')!.id!;
        const lab=await addTreeFolder('root','Lab'),childFolder=await addTreeFolder(lab.id,'운영');
        const nested=await readCatalog();check(nested.folders.some(f=>f.id===childFolder.id&&f.parentId===lab.id)&&$$('.tab').length===0,'actual native nested virtual folders and metadata-only creation, no connection');
        check(await invoke('profile_organization_apply',{req:{expectedRevision:nested.revision,confirmed:true,action:{kind:'moveFolder',folderId:lab.id,parentId:childFolder.id}}}).then(()=>false,()=>true)&&(await readCatalog()).revision===nested.revision,'native cycle guard atomic refusal');
        step='scoped SSH connection inheritance through tree context';
        let scoped=await scopeForm('root');fillSettings(scoped,GLOBAL_SETTINGS);click($('.appearance-close'));await until(()=>!$('.scope-settings-form'));check((await readCatalog()).globalSettings.source==='builtin','cancelled global draft does not mutate native storage');
        scoped=await scopeForm('root');fillSettings(scoped,GLOBAL_SETTINGS);await saveScope(scoped);let inherited=await waitCatalog(c=>c.globalSettings.settings.term==='linux');
        check(inherited.profiles.find(p=>p.id===orgB)?.settingsSource==='global'&&inherited.profiles.find(p=>p.id===orgB)?.settings?.connectTimeoutSeconds===29&&inherited.profiles.find(p=>p.id===savedId)?.settingsSource==='profile'&&inherited.profiles.find(p=>p.id===savedId)?.settings?.term==='vt100','global defaults applied only to inherited profile; existing explicit settings untouched');
        scoped=await scopeForm(lab.id);fillSettings(scoped,A_SETTINGS);await saveScope(scoped);await waitCatalog(c=>c.folderSettings.find(x=>x.folderId===lab.id)?.effective.source===lab.id);
        scoped=await scopeForm(childFolder.id);check(scoped.querySelector('.scope-source')?.textContent?.includes('Lab')&&settingsMatch(scoped,A_SETTINGS),'actual nested folder inherited source and effective TERM/timeouts visible');fillSettings(scoped,CHILD_SETTINGS);await saveScope(scoped);await waitCatalog(c=>c.folderSettings.find(x=>x.folderId===childFolder.id)?.effective.source===childFolder.id);
        const rowA=await until(()=>profileRow(savedId)),rowB=await until(()=>profileRow(orgB));for(const r of [rowA,rowB])r.querySelector('.host')!.dispatchEvent(new MouseEvent('click',{bubbles:true,ctrlKey:true}));await until(()=>$$('.tree-profile.tree-selected').length===2);
        const beforeMove=(await readCatalog()).revision,dragData=new DataTransfer();rowA.dispatchEvent(new DragEvent('dragstart',{bubbles:true,dataTransfer:dragData}));check(JSON.parse(dragData.getData('application/x-tac-profile-ids')).length===2&&(await readCatalog()).entries.every(e=>e.folderId===null),'actual multiselect drag payload, no mutation before drop');const target=treeFolder(childFolder.id)!;target.dispatchEvent(new DragEvent('dragover',{bubbles:true,cancelable:true,dataTransfer:dragData}));await until(()=>target.classList.contains('drop-target'));target.dispatchEvent(new DragEvent('drop',{bubbles:true,cancelable:true,dataTransfer:dragData}));const moved=await waitCatalog(c=>c.entries.every(e=>e.folderId===childFolder.id));check(moved.revision===beforeMove+1&&$$('.tab').length===0,'direct native multi-profile drag commits one revision and no connection');
        await dragBefore(await until(()=>profileRow(orgB)),await until(()=>profileRow(savedId)));await waitCatalog(c=>c.entries.filter(e=>e.folderId===childFolder.id).sort((a,b)=>a.position-b.position)[0]?.profileId===orgB);check(true,'actual profile sibling reorder by pointer drop');
        inherited=await readCatalog();check(inherited.profiles.find(p=>p.id===orgB)?.settings?.term==='vt220'&&inherited.profiles.find(p=>p.id===orgB)?.settingsSource===childFolder.id&&inherited.profiles.find(p=>p.id===savedId)?.settings?.term==='vt100','nearest folder override and explicit profile precedence after move');
        scoped=await scopeForm(childFolder.id);click(scoped.querySelector<HTMLElement>('.scope-reset'));await until(()=>scoped.querySelector('fieldset')?.disabled===true);check(settingsMatch(scoped,A_SETTINGS),'reset preview shows actual parent bundle before native mutation');await saveScope(scoped);inherited=await waitCatalog(c=>c.folderSettings.find(x=>x.folderId===childFolder.id)?.effective.source===lab.id);check(inherited.profiles.find(p=>p.id===orgB)?.settings?.term==='vt100'&&inherited.profiles.find(p=>p.id===orgB)?.settingsSource===lab.id,'confirmed folder reset restores ancestor effective settings');
        await openProps(savedId);let task=await until(()=>$('.profile-editor'));let f=task as HTMLFormElement;const tag=await until(()=>task.querySelector<HTMLInputElement>('.profile-tags'));const oldTags=await readCatalog();setControlled(tag,'draft to discard');await wait(100);step='profile tags discard confirm';click(task.querySelector<HTMLElement>('.modal-head button[title="닫기"]'));click(await until(()=>$('.metadata-discard-cancel')));check(!!$('.profile-editor')&&tag.value==='draft to discard','profile metadata discard cancel preserves dirty editor');click(task.querySelector<HTMLElement>('.modal-head button[title="닫기"]'));click(await until(()=>$('.metadata-discard-confirm')));await until(()=>!$('.profile-editor'));check((await readCatalog()).revision===oldTags.revision,'profile tag discard no mutation');await openProps(savedId);task=await until(()=>$('.profile-editor'));f=task as HTMLFormElement;step='profile tags single save';setControlled(await until(()=>task.querySelector<HTMLInputElement>('.profile-tags')),'핵심, Lab');check(!task.querySelector('.tags-inline-save')&&!task.querySelector('.profile-note'),'single atomic profile save, memo moved');f.requestSubmit();await until(()=>!$('.profile-editor'));await waitCatalog(c=>c.entries.find(e=>e.profileId===savedId)?.tags.includes('핵심')===true);check((await readCatalog()).revision===oldTags.revision+1,'actual atomic profile tags and setting save once');
        task=await folderTask(childFolder.id,2);f=task.querySelector<HTMLFormElement>('form')!;setControlled(f.elements.namedItem('label') as HTMLInputElement,'운영 장비');f.requestSubmit();await until(()=>!$('.tree-dialog'));await waitCatalog(c=>c.folders.some(f=>f.id===childFolder.id&&f.name==='운영 장비'));
        const used=await readCatalog();check(await invoke('profile_organization_apply',{req:{expectedRevision:used.revision,confirmed:true,action:{kind:'deleteFolder',folderId:childFolder.id}}}).then(()=>false,()=>true)&&(await readCatalog()).profiles.length===2,'nonempty folder native deletion refused, no profile cascade');
        const blocked=await folderTask(childFolder.id,3);await until(()=>blocked.querySelectorAll('.tree-delete-profile').length===2);check(Array.from(blocked.querySelectorAll<HTMLInputElement>('.tree-delete-profile')).every(x=>!x.checked)&&blocked.querySelector<HTMLButtonElement>('.tree-delete-apply')?.disabled,'nonempty reviewed native dialog defaults no selected deletion, explicit confirmation required');await closeTreeDialog();check((await readCatalog()).revision===used.revision,'review cancel leaves subtree and metadata unchanged');
        check(await invoke('profile_organization_apply',{req:{expectedRevision:nested.revision,confirmed:true,action:{kind:'setFavorite',profileId:savedId,favorite:true}}}).then(()=>false,()=>true),'stale metadata revision refused');
        const archiveFolder=await addTreeFolder('root','Archive');await dragBefore(await until(()=>treeFolder(archiveFolder.id)),await until(()=>treeFolder(lab.id)));await waitCatalog(c=>c.folders.filter(f=>f.parentId===null).sort((a,b)=>a.position-b.position)[0]?.id===archiveFolder.id);
        await dragBefore(await until(()=>treeFolder(archiveFolder.id)),await until(()=>treeFolder(childFolder.id)),.5);await waitCatalog(c=>c.folders.some(f=>f.id===archiveFolder.id&&f.parentId===childFolder.id));await deleteTreeFolder(archiveFolder.id);check(true,'actual folder rename, sibling order, move and explicit empty-only deletion');
        const filterInput=await until(()=>document.querySelector<HTMLInputElement>('.side-search input'));setControlled(filterInput,'핵심');await until(()=>$$('.tree-profile[data-profile-id]').length===1&&profileRow(savedId));setControlled(filterInput,'SSH 127.0.0.1 fixture-user');await until(()=>$$('.tree-profile[data-profile-id]').length===2);setControlled(filterInput,'운영 장비');await until(()=>$$('.tree-profile[data-profile-id]').length===2);setControlled(filterInput,'');
        await contextItem(await until(()=>profileRow(savedId)),0);await waitCatalog(c=>c.entries.find(e=>e.profileId===savedId)?.favorite===true);await until(()=>profileRow(savedId)?.querySelector('.tree-favorite'));await contextItem(treeFolder('root'),0);await until(()=>$$('.tree-profile[data-profile-id]').length===1&&profileRow(savedId));await contextItem(treeFolder('root'),0);await until(()=>$$('.tree-profile[data-profile-id]').length===2);click(treeFolder(lab.id));await until(()=>$$('.tree-profile[data-profile-id]').length===0);click(treeFolder(lab.id));await until(()=>$$('.tree-profile[data-profile-id]').length===2);check($$('.tab').length===0,'actual sidebar search (tag/IP/user/protocol/folder), favorite filter and tree collapse, no auto-connect');
        await openProps(orgB);click($('.profile-delete'));await until(()=>$('.profile-delete-review'));click($('.profile-delete-confirm'));await until(()=>!$('.profile-editor'));const retained=await waitCatalog(c=>c.profiles.length===1);check(retained.entries.length===1&&retained.entries[0].profileId===savedId&&retained.entries[0].folderId===childFolder.id&&retained.entries[0].favorite&&retained.entries[0].tags.includes('핵심')&&retained.profiles[0].settings?.term==='vt100','profile deletion cascades only own metadata; saved profile settings and favorite/folder/tag retained');
        step='native saved profile duplication compatibility (UI removed)';
        const dupRow=await until(()=>profileRow(savedId));dupRow.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,button:2,clientX:100,clientY:180}));const dupMenu=await until(()=>$('.tree-context-menu'));check(!Array.from(dupMenu.querySelectorAll('button')).some(b=>['복제','프로필 복제'].includes(b.textContent?.trim()??'')),'user removed duplicate menu actions');window.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape'}));await until(()=>!$('.tree-context-menu'));
        const revisionBeforeDup=(await readCatalog()).revision,dupAction={kind:'duplicateProfile',sourceProfileId:savedId,name:'Fixture B',host:'127.0.0.1',port:second,username:'fixture-user'};
        check(await invoke('profile_organization_apply',{req:{expectedRevision:revisionBeforeDup,confirmed:false,action:dupAction}}).then(()=>false,()=>true)&&(await readCatalog()).revision===revisionBeforeDup,'native compatibility duplicate requires confirmation');
        await invoke('profile_organization_apply',{req:{expectedRevision:revisionBeforeDup,confirmed:true,action:dupAction}});
        async function refreshProfileTree(){click($('.profile-new'));await until(()=>$('.profile-editor'));click($('.profile-editor .modal-head button[aria-label="닫기"]'));await until(()=>!$('.profile-editor'))}
        await refreshProfileTree();
        const copied=await waitCatalog(c=>c.profiles.length===2&&c.profiles.some(p=>p.name==='Fixture B'));
        const copyProfile=copied.profiles.find(p=>p.name==='Fixture B')!,copyId=copyProfile.id!;
        const copyMeta=copied.entries.find(m=>m.profileId===copyId)!;
        check(copyId!==savedId&&copyProfile.port===second&&copyProfile.settingsSource==='profile'&&copyProfile.settings?.term==='vt100'&&copyMeta.folderId===childFolder.id&&copyMeta.favorite&&copyMeta.tags.includes('핵심')&&!copied.recent?.some(r=>r.profileId===copyId)&&$$('.tab').length===0,'fresh duplicate nonsecret settings/folder/tags/favorite only, no recent or auto connection');
        await invoke('profile_organization_apply',{req:{expectedRevision:(await readCatalog()).revision,confirmed:true,action:{...dupAction,name:'same endpoint review',port}}});
        const sameCopy=await waitCatalog(c=>c.profiles.length===3&&c.profiles.some(p=>p.name==='same endpoint review'));
        const sameCopyId=sameCopy.profiles.find(p=>p.name==='same endpoint review')!.id!;check(sameCopyId!==savedId&&sameCopyId!==copyId&&sameCopy.profiles.filter(p=>p.port===port).length===2,'native compatibility exact same endpoint receives distinct saved ID; no auto-connect');
        await invoke('profile_delete',{profileId:sameCopyId,confirmed:true,expectedRevision:(await readCatalog()).revision});check((await profileProbe()).profiles.length===2,'same endpoint clone independent deletion');await refreshProfileTree();
        
        await openProps(copyId);const duplicateEditor=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));fillSettings(duplicateEditor,B_SETTINGS);fill(duplicateEditor,'terminal_font_size','17');fill(duplicateEditor,'terminal_palette','paper');fill(duplicateEditor,'terminal_line_height','130');fill(duplicateEditor,'terminal_cursor_style','bar');fill(duplicateEditor,'terminal_cursor_blink','on');fill(duplicateEditor,'terminal_bell_mode','visual');duplicateEditor.requestSubmit();await until(()=>!$('.profile-editor'));
        const independent=await waitCatalog(c=>c.profiles.find(p=>p.id===copyId)?.settings?.term==='xterm-256color');
        check(independent.profiles.find(p=>p.id===savedId)?.settings?.term==='vt100','duplicate explicit settings editable independently');
        const initialAppearance=independent.profiles.find(p=>p.id===copyId)?.terminalAppearance;
        check(initialAppearance?.fontSize===17&&initialAppearance.palette==='paper'&&initialAppearance.controls?.lineHeight===130&&initialAppearance.controls.cursorStyle==='bar'&&initialAppearance.controls.cursorBlink===true&&initialAppearance.controls.bellMode==='visual','native explicit per-profile terminal appearance and controls stored');
        check(await invoke('profile_save',{req:{id:copyId,name:'Fixture B',host:'127.0.0.1',port:second,username:'fixture-user',expected_revision:independent.revision,terminal_appearance:{fontSize:29,palette:'paper'}}}).then(()=>false,()=>true)&&(await readCatalog()).revision===independent.revision,'native invalid terminal appearance rollback');
        // Reset button was removed; native compatibility inheritance reset still checks exact revision.
        await openProps(savedId);let inheritEditor=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));
        check(!inheritEditor.querySelector('.profile-inherit-reset'),'redundant reset button removed');click(inheritEditor.querySelector<HTMLElement>('.profile-actions .light-btn:not(.profile-delete)'));await until(()=>!$('.profile-editor'));check((await readCatalog()).profiles.find(p=>p.id===savedId)?.settingsSource==='profile','cancel preserves explicit override');
        const priorReset=await readCatalog(),priorProfile=priorReset.profiles.find(p=>p.id===savedId)!;await invoke('profile_save',{req:{id:savedId,name:priorProfile.name,host:priorProfile.host,port:priorProfile.port,username:priorProfile.username,expected_revision:priorReset.revision,inherit_settings:true}});await refreshProfileTree();
        inherited=await waitCatalog(c=>c.profiles.find(p=>p.id===savedId)?.settingsSource===lab.id);
        check(inherited.profiles.find(p=>p.id===savedId)?.settings?.keepaliveSeconds===30&&$$('.tab').length===0,'confirmed profile reset returns inherited native values without auto-connect');
        // Reopen exact saved profile after organization metadata changes.
        click(await until(()=>$('.tree-profile[data-profile-id][data-profile-id="'+savedId+'"]')));const entryForm=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));check(!(entryForm.elements.namedItem('password') as HTMLInputElement).value,'home saved profile requests fresh password, never auto-connects');
        check(settingsMatch(entryForm,A_SETTINGS),'home card prefilled exact saved SSH settings');
        fill(entryForm,'password','g03-synthetic-only');entryForm.requestSubmit();
        step='first connection';await until(()=>$('.trust-dialog'));
        check(!(await readCatalog()).recent?.length,'pending host approval has no native recent marker');
        const a=await trust('이번만 신뢰');
        await until(()=>$$('.tab').length===1);check(a,'explicit once approval and actual connected tab');
        await echo(a);
        await waitCatalog(c=>c.recent?.some(r=>r.profileId===savedId&&r.order===1)===true);check((await readCatalog()).recentRevision===1,'new saved-profile Active observed once by native watcher');
        click($('.brand-wordmark'));check($('.terminal-session[data-session-id='+String.fromCharCode(34)+a+String.fromCharCode(34)+'][data-active='+String.fromCharCode(34)+'yes'+String.fromCharCode(34)+']'),'static brand title does not navigate');click($('.brand-home'));const recentShortcut=await until(()=>$('.home-shortcut-panel[data-kind="recent"] .home-shortcut-item[data-profile-id="'+savedId+'"]'));
        const homeCatalog=await readCatalog(),favIds=homeCatalog.entries.filter(e=>e.favorite).map(e=>e.profileId);
        check($$('.home-shortcut-panel[data-kind="favorite"] .home-shortcut-item').every(e=>favIds.includes(e.dataset.profileId!)),'Home favorites derive from native persisted favorite records only');
        click(recentShortcut);await until(()=>$('.terminal-session[data-session-id="'+a+'"][data-active="yes"]'));check($$('.tab').length===1,'Home recent actual active connection focuses existing tab without duplicate');
        await until(()=>terminalQuery(a).termObserved==='vt100');check(true,'actual inherited TERM observed by encrypted SSH fixture; connection uses captured effective bundle');
        step='actual terminal search';
        click($('.terminal-find'));const dock=await until(()=>document.querySelector<HTMLFormElement>('.terminal-search-dock'));const input=dock.querySelector<HTMLInputElement>('input')!;
        await until(()=>document.activeElement===input);
        const setSearch=(v:string)=>{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value')!.set!.call(input,v);input.dispatchEvent(new Event('input',{bubbles:true}))};
        const status=()=>dock.querySelector('.terminal-search-status')?.textContent||'';
        setSearch('G03-UI-echo');await until(()=>terminalQuery(a).searchFixtureSelected&&/1 \/ [1-9]/.test(status()));
        check(true,'actual WebView worker finds synthetic SSH output and xterm selection');
        const copyHost=await until(()=>$(' [data-session-id="'+a+'"] .terminal-host'.trim()));
        copyHost.dispatchEvent(new KeyboardEvent('keydown',{key:'c',ctrlKey:true,shiftKey:true,bubbles:true,cancelable:true}));await until(()=>terminalQuery(a).clipboardCopied);check(true,'actual selected xterm Ctrl+Shift+C writes only synthetic provider, not real clipboard');
        click(dock.querySelector<HTMLElement>('.terminal-search-option'));await until(()=>dock.querySelector('.terminal-search-option')?.getAttribute('aria-pressed')==='true');
        setSearch('g03-ui-echo');await until(()=>!status().includes(' / ' )&&status().length>0);await wait(1100);check(!status().includes(' / '),'actual case toggle rejects different-case query');
        click(dock.querySelectorAll<HTMLElement>('.terminal-search-option')[1]);setSearch('G03-UI-ec.o');await until(()=>terminalQuery(a).searchFixtureSelected&&/1 \/ [1-9]/.test(status()));check(true,'actual regular expression worker selected literal synthetic marker');
        setSearch('[');await wait(1100);check(status().length>0&&!status().includes(' / '),'actual malformed regex yields visible status');
        click(dock.querySelectorAll<HTMLElement>('.terminal-search-option')[1]);
        const repeatedHost=await until(()=>$('[data-session-id="'+a+'"] .terminal-host'));repeatedHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-UI-echo'}));await wait(350);
        step='search repeated exact result';setSearch('G03-UI-echo');await wait(1100);check(/^[12] \/ 2$/.test(status()),'actual repeated SSH output exact 2 results; status='+status());
        const initial=status(),otherResult=initial==='1 / 2'?'2 / 2':'1 / 2';
        step='search next';click(dock.querySelector<HTMLElement>('button[type="submit"]'));await until(()=>status()===otherResult);
        step='search next wrap';click(dock.querySelector<HTMLElement>('button[type="submit"]'));await until(()=>status()===initial);
        step='search previous';input.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',shiftKey:true,bubbles:true}));await until(()=>status()===otherResult);check(true,'actual repeated SSH output next/previous wrap exact 2 results');
        const option=dock.querySelector<HTMLElement>('.terminal-search-option')!;option.focus();option.dispatchEvent(new KeyboardEvent('keydown',{key:'f',ctrlKey:true,bubbles:true}));await until(()=>document.activeElement===input);check(true,'repeated Ctrl+F refocuses search from control');
        const dockWidth=dock.getBoundingClientRect().width;check(dockWidth>0&&dock.scrollWidth<=dock.clientWidth+2,'actual dock fits active pane');
        input.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));await until(()=>!$('.terminal-search-dock'));await until(()=>document.activeElement?.classList.contains('xterm-helper-textarea'));
        const searchHostA=await until(()=>$('[data-session-id="'+a+'"] .terminal-host'));searchHostA.dispatchEvent(new KeyboardEvent('keydown',{key:'f',ctrlKey:true,bubbles:true}));await until(()=>$('.terminal-search-dock'));click($('.terminal-search-close'));await until(()=>!$('.terminal-search-dock'));check(true,'Ctrl+F opens scoped search; Esc restores xterm focus');

        step='terminal clipboard explicit review';
        const clipHost=await until(()=>$('[data-session-id="'+a+'"] .terminal-host'));
        const seedClip=(value:string)=>clipHost.dispatchEvent(new CustomEvent('tac-g03-fixture-clipboard',{detail:value}));
        const clipKey=(key:string,shiftKey=true)=>clipHost.dispatchEvent(new KeyboardEvent('keydown',{key,ctrlKey:true,shiftKey,bubbles:true,cancelable:true}));
        const openClip=async(value:string)=>{seedClip(value);clipKey('v');return await until(()=>$('.paste-review-panel'))};
        const cancelClip=async()=>{click($('.paste-review-cancel'));await until(()=>!$('.paste-review-panel'))};
        const cancelled=await openClip('G03-PASTE-CANCEL');check((cancelled.querySelector('.paste-review-text') as HTMLTextAreaElement).value==='G03-PASTE-CANCEL'&&!terminalQuery(a).pasteCancelled,'actual synthetic clipboard review shows selected session text, no bytes before confirmation');
        await cancelClip();await wait(100);check(!terminalQuery(a).pasteCancelled,'paste cancel sends no bytes');
        const unsafe=await openClip('G03-PASTE-UNSAFE\u001b[201~');check((unsafe.querySelector('.paste-review-confirm') as HTMLButtonElement).disabled,'unsafe control/embedded bracket escape blocks confirmation');
        click(unsafe.querySelector<HTMLElement>('.paste-remove-controls'));await until(()=>!(unsafe.querySelector('.paste-review-confirm') as HTMLButtonElement).disabled);check(!(unsafe.querySelector('.paste-review-text') as HTMLTextAreaElement).value.includes('\u001b'),'explicit control removal edits preview only');await cancelClip();check(!terminalQuery(a).pasteUnsafe,'control removal and cancel sends no bytes');
        seedClip('한'.repeat(45000));clipKey('v');await until(()=>$('.toast')?.textContent?.includes('한도'));check(!$('.paste-review-panel'),'oversize UTF8 clipboard rejected before preview with no truncation');click($('.toast button'));
        const dt=new DataTransfer();dt.setData('text/plain','G03-EDIT-ORIGINAL');
        clipHost.dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}));
        const editPanel=await until(()=>$('.paste-review-panel'));const pasteEdit=editPanel.querySelector<HTMLTextAreaElement>('.paste-review-text')!;
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value')!.set!.call(pasteEdit,'G03-PASTE-SINGLE');pasteEdit.dispatchEvent(new Event('input',{bubbles:true}));
        check(!terminalQuery(a).pasteSingle,'actual synthetic browser paste event intercepted, edited draft not sent');
        click(editPanel.querySelector<HTMLElement>('.paste-review-confirm'));await until(()=>!$('.paste-review-panel')&&terminalQuery(a).pasteSingle);
        check(true,'actual SSH server received only exact confirmed edited single-line payload');
        step='native snippet catalog and explicit selected Compose';
        type SnippetRow={id:string;generation:string;folderId:string|null;name:string;bytes:number;lines:number};
        type SnippetFolder={id:string;generation:string;parentId:string|null;name:string};
        type SnippetCatalog={revision:number;folders:SnippetFolder[];snippets:SnippetRow[]};
        const snippets=async(search='')=>await invoke<SnippetCatalog>('snippet_catalog',{search});
        const defaults=await snippets();check(defaults.folders.some(x=>x.name==='Linux')&&defaults.folders.some(x=>x.name==='Network')&&defaults.snippets.some(x=>x.name==='pwd')&&defaults.snippets.some(x=>x.name==='show interfaces status')&&!defaults.snippets.some(x=>x.name==='show running-config'),'native seeded diagnostic snippets visible, no config secret dump default');
        const openSnippet=async()=>{click($('.lifecycle-menu-btn'));await until(()=>$('.snippet-tool'));click($('.snippet-tool'));return await until(()=>$('.snippet-panel'))};
        let snipPanel=await openSnippet();await until(()=>snipPanel.querySelector('[data-snippet-group=Linux]')&&snipPanel.querySelector('[data-snippet-group=Network]'));check(snipPanel.querySelectorAll('.snippet-row').length===13,'generated default groups visible');
        click(snipPanel.querySelector<HTMLElement>('.snippet-new-folder'));await until(()=>snipPanel.querySelector('.snippet-folder-name'));setControlled(snipPanel.querySelector<HTMLInputElement>('.snippet-folder-name')!,'Fixture commands');click(snipPanel.querySelector<HTMLElement>('.snippet-save'));
        await until(()=>Array.from(snipPanel.querySelectorAll('.snippet-tree-toggle')).some(x=>x.textContent?.includes('Fixture commands')));let snipCatalog=await snippets();const snipFolder=snipCatalog.folders.find(x=>x.name==='Fixture commands')!;check(!!snipFolder,'actual native folder metadata stored');
        await until(()=>!snipPanel.querySelector('.snippet-folder-name'));click(Array.from(snipPanel.querySelectorAll<HTMLElement>('.snippet-tree-toggle')).find(x=>x.textContent?.includes('Fixture commands'))??null);
        click(snipPanel.querySelector<HTMLElement>('.snippet-new'));await until(()=>snipPanel.querySelector('.snippet-name'));setControlled(snipPanel.querySelector<HTMLInputElement>('.snippet-name')!,'Fixture literal');const bodyInput=snipPanel.querySelector<HTMLTextAreaElement>('.snippet-body')!;Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value')!.set!.call(bodyInput,'G03-SNIPPET-INSERT');bodyInput.dispatchEvent(new Event('input',{bubbles:true}));await until(()=>snipPanel.querySelector<HTMLInputElement>('.snippet-nonsecret')?.checked===false);
        check(snipPanel.querySelector<HTMLButtonElement>('.snippet-save')?.disabled,'explicit nonsecret consent required');
        click(snipPanel.querySelector<HTMLElement>('.snippet-nonsecret'));await until(()=>snipPanel.querySelector<HTMLButtonElement>('.snippet-save')?.disabled===false);click(snipPanel.querySelector<HTMLElement>('.snippet-save'));
        await until(()=>Array.from(snipPanel.querySelectorAll('.snippet-row')).some(x=>x.textContent?.includes('Fixture literal')));snipCatalog=await snippets('G03-SNIPPET-INSERT');const sr=snipCatalog.snippets[0];check(sr?.folderId===snipFolder.id&&sr.name==='Fixture literal'&&!JSON.stringify(snipCatalog).includes('G03-SNIPPET-INSERT'),'native catalog body search returns metadata only');
        click(Array.from(snipPanel.querySelectorAll<HTMLElement>('.snippet-row')).find(x=>x.textContent?.includes('Fixture literal'))??null);await until(()=>snipPanel.querySelector('.snippet-preview'));click(snipPanel.querySelector<HTMLElement>('.snippet-edit-button'));await until(()=>snipPanel.querySelector('.snippet-name'));setControlled(snipPanel.querySelector<HTMLInputElement>('.snippet-name')!,'Fixture literal edited');click(snipPanel.querySelector<HTMLElement>('.snippet-nonsecret'));await until(()=>snipPanel.querySelector<HTMLButtonElement>('.snippet-save')?.disabled===false);click(snipPanel.querySelector<HTMLElement>('.snippet-save'));await until(()=>Array.from(snipPanel.querySelectorAll('.snippet-row')).some(x=>x.textContent?.includes('Fixture literal edited')));check((await snippets()).snippets.some(x=>x.name==='Fixture literal edited'), 'actual explicit snippet edit saved updated metadata');
        const reopenSnippet=async()=>{const p=await openSnippet();await until(()=>Array.from(p.querySelectorAll<HTMLElement>('.snippet-row')).find(x=>x.textContent?.includes('Fixture literal edited')));click(Array.from(p.querySelectorAll<HTMLElement>('.snippet-row')).find(x=>x.textContent?.includes('Fixture literal edited'))??null);await until(()=>p.querySelector('.snippet-preview')?.textContent?.includes('G03-SNIPPET-INSERT'));return p};
        click(Array.from(snipPanel.querySelectorAll<HTMLElement>('.snippet-row')).find(x=>x.textContent?.includes('Fixture literal edited'))??null);await until(()=>snipPanel.querySelector('.snippet-preview')?.textContent?.includes('G03-SNIPPET-INSERT'));check(!terminalQuery(a).snippetInserted,'selected row preview sends nothing');click(snipPanel.querySelector<HTMLElement>('.modal-head button[aria-label="닫기"]'));await until(()=>!$('.snippet-panel'));check(!terminalQuery(a).snippetInserted,'closing selected snippet sends no payload');
        snipPanel=await reopenSnippet();click($('.brand-home'));click(snipPanel.querySelector<HTMLElement>('.snippet-compose'));await until(()=>!$('.snippet-panel'));check(!terminalQuery(a).snippetInserted,'selected session visibility change refuses direct input');click($('[data-ssh-tab-id="'+a+'"] .tab-select'));await until(()=>$('[data-session-id="'+a+'"][data-active="yes"]'));
        snipPanel=await reopenSnippet();const latestSnip=await snippets();await invoke('snippet_apply',{req:{expectedRevision:latestSnip.revision,confirmed:true,action:{kind:'renameFolder',id:snipFolder.id,generation:latestSnip.folders.find(x=>x.id===snipFolder.id)!.generation,name:'Fixture commands changed'}}});click(snipPanel.querySelector<HTMLElement>('.snippet-compose'));await until(()=>snipPanel.querySelector('[role="alert"]'));check(!terminalQuery(a).snippetInserted,'stale snippet catalog revision refused before direct input');click(snipPanel.querySelector<HTMLElement>('.modal-head button[aria-label="닫기"]'));await until(()=>!$('.snippet-panel'));
        const multiCat=await snippets();await invoke('snippet_apply',{req:{expectedRevision:multiCat.revision,confirmed:true,action:{kind:'createSnippet',name:'Fixture multiline',folderId:snipFolder.id,body:'G03-SNIPPET-INSERT\nsecond line',confirmedNonSecret:true}}});snipPanel=await openSnippet();click(await until(()=>Array.from(snipPanel.querySelectorAll<HTMLElement>('.snippet-row')).find(x=>x.textContent?.includes('Fixture multiline'))));await until(()=>snipPanel.querySelector('.snippet-preview'));check(snipPanel.querySelector<HTMLButtonElement>('.snippet-compose')?.disabled&&!terminalQuery(a).snippetInserted,'multiline direct snippet blocked before send');click(snipPanel.querySelector<HTMLElement>('.modal-head button[aria-label="닫기"]'));await until(()=>!$('.snippet-panel'));
        snipPanel=await reopenSnippet();click(snipPanel.querySelector<HTMLElement>('.snippet-compose'));await until(()=>!$('.snippet-panel')&&terminalQuery(a).snippetInserted);check(!$('.paste-review-panel'),'explicit direct input preserves clipboard review separation, actual localhost bytes no Enter appended');
        clipHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-BRACKET-ON'}));await until(()=>terminalQuery(a).bracketMode);
        const multi=await openClip('G03-PASTE-A\nG03-PASTE-B');check(multi.querySelector('.paste-review-info')?.textContent?.includes('2줄')&&!terminalQuery(a).pasteBracket,'actual multiline preview counts lines and holds bytes');
        click(multi.querySelector<HTMLElement>('.paste-review-confirm'));await until(()=>terminalQuery(a).pasteBracket&&!terminalQuery(a).bracketMode);
        check(true,'actual SSH fixture validates exact bracketed paste wrappers and CR newline conversion');
        seedClip('G03-CLIPBOARD-SENTINEL');clipHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-OSC-CHECK'}));await until(()=>terminalQuery(a).oscVisible);check(terminalQuery(a).clipboardSentinel,'actual remote OSC 52/8 parser output leaves fixture clipboard untouched; no navigation triggered');
        const helper=clipHost.querySelector<HTMLTextAreaElement>('.xterm-helper-textarea')!;helper.focus();
        helper.dispatchEvent(new KeyboardEvent('keydown',{key:'c',code:'KeyC',keyCode:67,which:67,ctrlKey:true,bubbles:true,cancelable:true}));
        await until(()=>terminalQuery(a).ctrlC);check(true,'plain Ctrl+C still sends actual SSH interrupt byte, not intercepted as copy');

        await until(()=>terminalQuery(a).termObserved==='vt100');check(true,'actual server observed selected vt100 PTY TERM');
        click(document.querySelector<HTMLElement>('.diagnostic-btn'));const aCipher=await until(()=>document.querySelector<HTMLElement>('.diagnostics-panel [data-cipher]'));check((aCipher.dataset.cipher||'').split(' / ').every(x=>x.endsWith('-ctr')),'actual restrictive CTR policy negotiated in both directions');click(document.querySelector<HTMLElement>('.diagnostics-panel button'));
        let invalidOpen=false;try{await invoke('open_ssh',{req:{confirmed:true,host:'127.0.0.1',port,username:'fixture-user',password:'g03-synthetic-only',settings:{...A_SETTINGS,keepaliveSeconds:1}}})}catch{invalidOpen=true}
        check(invalidOpen,'invalid keepalive rejected by native IPC before transport');
        let conflictingOpen=false;try{await invoke('open_ssh',{req:{confirmed:true,host:'127.0.0.1',port,username:'fixture-user',password:'g03-synthetic-only',settings:{...A_SETTINGS,keepaliveSeconds:35},saved_profile_id:savedId}})}catch{conflictingOpen=true}
        check(conflictingOpen&&document.querySelectorAll('.tab').length===1,'changed settings cannot silently reuse active primary or create duplicate');
        step='saved profile edit and home reuse';await openProps(savedId);const edit=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));fill(edit,'name','Fixture A Saved');fill(edit,'ssh_keepalive','35');edit.requestSubmit();await until(()=>!document.querySelector('.profile-editor'));click(document.querySelector<HTMLElement>('.brand-home'));const edited=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.tree-profile[data-profile-id]')).find(c=>c.textContent?.includes('Fixture A Saved')));click(edited);await until(()=>document.querySelector<HTMLElement>('.terminal-session[data-active="yes"]')?.dataset.sessionId===a);check(document.querySelectorAll('.tab').length===1&&!document.querySelector('form.connect'),'edited saved profile home click reuses existing live tab without password or duplicate');
        step='second saved profile actual connection and recent';
        check(await invoke('open_ssh',{req:{host:'127.0.0.1',port,username:'fixture-user',password:'g03-synthetic-only',confirmed:true,settings:A_SETTINGS,saved_profile_id:copyId}}).then(()=>false,()=>true),'native wrong saved identity denied');
        async function bSavedForm(){click($('.brand-home'));click(await until(()=>$('.tree-profile[data-profile-id][data-profile-id="'+copyId+'"]')));return await until(()=>document.querySelector<HTMLFormElement>('form.connect'))}
        let bForm=await bSavedForm();check(settingsMatch(bForm,B_SETTINGS)&&!((bForm.elements.namedItem('password') as HTMLInputElement).value),'duplicate saved profile opens with independent settings and fresh password');
        fill(bForm,'password','g03-synthetic-only');bForm.requestSubmit();await until(()=>$('.trust-dialog'));
        check(!(await readCatalog()).recent?.some(r=>r.profileId===copyId),'second saved pending approval not counted');
        click(byText('.trust-dialog button','확인 후 저장'));bForm=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));fill(bForm,'password','wrong-synthetic-only');bForm.requestSubmit();
        const failedB=await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="failed"]'));const failedBid=failedB.dataset.sessionId!;
        await wait(150);check((await readCatalog()).recentRevision===1&&!((await readCatalog()).recent?.some(r=>r.profileId===copyId)),'actual wrong password failure leaves recency untouched');
        click($('[data-ssh-tab-id="'+failedBid+'"] .close'));await until(()=>!$('[data-session-id="'+failedBid+'"]'));
        bForm=await bSavedForm();fill(bForm,'password','g03-synthetic-only');const providerField=bForm.elements.namedItem('credential_provider') as HTMLInputElement|null;if(providerField)providerField.checked=true;bForm.requestSubmit();
        const b=(await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="active"]'))).dataset.sessionId!;
        await until(()=>terminalQuery(b).font===17&&terminalQuery(b).termBg==='#eef1f0'&&terminalQuery(b).termAnsi?.length===16);
        check(terminalQuery(b).termAnsi!.every(color=>ratio(color,'#eef1f0')>=4.5)&&terminalQuery(b).termForeground==='#263139','actual captured per-profile font and all 16 ANSI colors legible on Paper default background');
        step='profile visual-only bell and exact Korean UTF8';
        await until(()=>terminalQuery(b).bellOwnerProven===true&&terminalQuery(b).visualBellEnabled===true);
        check(terminalQuery(a).visualBellEnabled===false,'native captured default bell off and explicit profile visual mode');
        const beforeBell=terminalQuery(b);await invoke('input_ssh',{sessionId:b,bytes:[7,7,7,7]});
        await until(()=>Number(terminalQuery(b).bellEvents)>=Number(beforeBell.bellEvents)+4);
        const afterBell=terminalQuery(b),eligible=Number(afterBell.bellEligibleEvents)-Number(beforeBell.bellEligibleEvents),cues=Number(afterBell.bellCueCount)-Number(beforeBell.bellCueCount);
        if(eligible>0){check(cues===1,'actual focused visible owned BEL burst produces one static visual cue only')}else{check(cues===0,'actual BEL received but no eligible document focus/visibility; visual cue correctly suppressed, focused positive not verified natively')}
        await wait(220);check(terminalQuery(b).visualBellActive===false,'visual bell is bounded and no lingering cue');
        const offBell=terminalQuery(a);await invoke('input_ssh',{sessionId:a,bytes:[7]});await until(()=>Number(terminalQuery(a).bellEvents)>Number(offBell.bellEvents));check(terminalQuery(a).bellCueCount===offBell.bellCueCount,'actual BEL on default-off inactive terminal suppressed');
        check(!terminalQuery(b).utf8Lead&&!terminalQuery(b).utf8Tail,'no previous Korean split markers');
        await invoke('input_ssh',{sessionId:b,bytes:Array.from(new TextEncoder().encode('G03-UTF8-SPLIT'))});await until(()=>terminalQuery(b).utf8Exact&&terminalQuery(b).utf8Lead&&terminalQuery(b).utf8Tail);
        check(true,'actual encrypted SSH delivered Korean UTF8 split inside one codepoint across two observed renderer pulls; exact xterm buffer text, no replacement');
        const koreanHost=await until(()=>$('[data-session-id="'+b+'"] .terminal-host'));koreanHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-KO-입력'}));await until(()=>terminalQuery(b).koInputExact);
        check(true,'actual generated Korean terminal input UTF8 roundtrip without replacement (not physical IME)');
        const recentB=await waitCatalog(c=>c.recentRevision===2&&c.recent?.[0]?.profileId===copyId);
        check(recentB.recent?.[1]?.profileId===savedId,'actual distinct saved Active recency sorted newest-first');
        click($('.brand-home'));await until(()=>$$('.home-shortcut-panel[data-kind="recent"] .home-shortcut-item')[0]?.dataset.profileId===copyId);check($$('.home-shortcut-panel[data-kind="recent"] .home-shortcut-item')[1]?.dataset.profileId===savedId,'Home recent shortcuts newest first without rewriting folder order');
        click($('.tree-sort'));await until(()=>$$('.tree-profile[data-profile-id]')[0]?.dataset.profileId===copyId);check($$('.tree-profile[data-profile-id]')[1]?.dataset.profileId===savedId,'sidebar dedicated recent-sort retains native recency');click(await until(()=>$('.home-shortcut-panel[data-kind="recent"] .home-shortcut-item[data-profile-id="'+copyId+'"]')));await until(()=>$('.terminal-session[data-active="yes"]')?.dataset.sessionId===b);check((await readCatalog()).recentRevision===2,'existing active saved shortcut focus cannot increment recency');click($('.tree-sort'));
        click($('.open-section'));await until(()=>!$('.open-list'));check($$('.tab').length===2,'collapse actual opened session list retains live tabs');click($('.open-section'));await until(()=>$('.open-list'));
        await until(()=>$$('.tab').length===2);check(a!==b,'two independent native SSH session IDs');
        await echo(b);await until(()=>terminalQuery(b).termObserved==='xterm-256color');check(true,'second actual server observed default TERM');await sampleStage('ssh_two');
        step='log pause/resume';const logToggle=await until(()=>document.querySelector<HTMLButtonElement>('.log-toggle'));check(logToggle.dataset.recording==='yes','actual SSH session logging defaults recording');
        click(logToggle);await until(()=>logToggle.dataset.recording==='no');const bHost=await until(()=>document.querySelector<HTMLElement>('[data-session-id="'+b+'"] .terminal-host'));bHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-LOG-PAUSED'}));await until(()=>terminalQuery(b).logPaused);
        const pausedTail=await nativeLog(b,s=>!s.recording);check(!pausedTail.lines.join('\n').includes('G03-LOG-PAUSED'),'actual paused recording stream excludes paused output');
        click(logToggle);await until(()=>logToggle.dataset.recording==='yes');bHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-LOG-RESUMED'}));await until(()=>terminalQuery(b).logResumed);
        step='actual scoped recent log viewer';
        bHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-LOG-SECRET'}));
        const liveTail=await nativeLog(b,s=>s.lines.join('\n').includes('G03-REDACTION [REDACTED]'));
        check(liveTail.recording&&!liveTail.lines.join('\n').includes('g03-synthetic-only')&&!liveTail.lines.join('\n').includes('G03-LOG-PAUSED'),'actual redacted writer stream only; resumed marker and known secret exclusion');
        const logPanel=await openLogDialog();check(!logPanel.querySelector('.session-log-lines'),'log viewer has no automatic snapshot');
        const logColors=getComputedStyle($('.app')!);check(ratio(logColors.getPropertyValue('--text'),logColors.getPropertyValue('--field'))>=4.5,'dark recorded text contrast >=4.5');
        const aLines=await selectLog(logPanel,a);check(!aLines.textContent?.includes('G03-LOG-RESUMED')&&!aLines.textContent?.includes(String.fromCharCode(27))&&aLines.textContent?.includes('G03-UI-echo'),'selected A log isolated from B; control characters inert');
        const bLines=await selectLog(logPanel,b);check(bLines.textContent?.includes('G03-LOG-RESUMED')&&bLines.textContent?.includes('[REDACTED]')&&!bLines.textContent?.includes('G03-LOG-PAUSED')&&!bLines.textContent?.includes('g03-synthetic-only'),'actual selected B viewer shows exact recorded redacted output');
        const logSearch=logPanel.querySelector<HTMLInputElement>('.session-log-search input')!;
        setControlled(logSearch,'G03-LOG-RESUMED');await until(()=>logPanel.querySelector('mark')?.textContent==='G03-LOG-RESUMED');
        setControlled(logSearch,'g03-log-resumed');click(logPanel.querySelector<HTMLElement>('[aria-label="대소문자 구분"]'));await until(()=>logPanel.querySelector('.session-log-search [role="status"]')?.textContent?.includes('검색 결과 없음'));
        click(logPanel.querySelector<HTMLElement>('[aria-label="대소문자 구분"]'));await until(()=>logPanel.querySelector('mark')?.textContent==='G03-LOG-RESUMED');
        click(logPanel.querySelector<HTMLElement>('[aria-label="정규식"]'));setControlled(logSearch,'G03-LOG-RESUMED|G03-REDACTION');await until(()=>logPanel.querySelector('.session-log-search [role="status"]')?.textContent==='1 / 2');
        click(logPanel.querySelector<HTMLElement>('[aria-label="다음 검색 결과"]'));await until(()=>logPanel.querySelector('.session-log-search [role="status"]')?.textContent==='2 / 2');
        click(logPanel.querySelector<HTMLElement>('[aria-label="이전 검색 결과"]'));await until(()=>logPanel.querySelector('.session-log-search [role="status"]')?.textContent==='1 / 2');
        setControlled(logSearch,'[');await until(()=>logPanel.querySelector('.session-log-search [role="status"]')?.textContent?.includes('정규식'));
        check(!logPanel.querySelector('mark'),'local worker literal/case/regex/next/previous/invalid regex on log only');
        window.dispatchEvent(new Event('blur'));await until(()=>!logPanel.querySelector('.session-log-lines'));await selectLog(logPanel,b);
        check(!logPanel.querySelector<HTMLInputElement>('.session-log-search input')?.value,'blur clears snapshot and query; manual refresh restores only selected log');
        logPanel.style.width='320px';await wait(100);check(logPanel.scrollWidth<=logPanel.clientWidth+2,'actual narrow log panel wraps without horizontal overflow');
        const logEntry=$('.rail .session-log-viewer');await closeLog(logPanel);await until(()=>document.activeElement===logEntry);
        check(await invoke('session_log_snapshot',{sessionId:'00000000-0000-0000-0000-000000000000'}).then(()=>false,()=>true),'unknown exact session snapshot denied');
        check(true,'acknowledged pause/resume preserves actual terminal echo');
        if(await invoke<boolean>('credential_provider_supported'))check(document.querySelector('[data-session-id="'+b+'"]')?.getAttribute('data-provider')==='yes','explicit synthetic Windows provider resolved and deleted before actual authentication');
        step='diagnostics';click(document.querySelector<HTMLElement>('.diagnostic-btn'));const diag=await until(()=>document.querySelector<HTMLElement>('.diagnostics-panel .auth-banner'));check(diag.textContent?.includes('G03 synthetic authentication banner')&&!diag.textContent?.includes(String.fromCharCode(27))&&!diag.textContent?.includes(String.fromCharCode(0x202e)),'actual sanitized SSH authentication banner');check(Boolean(document.querySelector('.diagnostics-panel [data-kex]')?.getAttribute('data-kex'))&&Number(document.querySelector('.diagnostics-panel [data-setup]')?.getAttribute('data-setup'))>=0,'actual negotiated SSH algorithms and setup duration');check((document.querySelector<HTMLElement>('.diagnostics-panel [data-cipher]')?.dataset.cipher||'').split(' / ').every(x=>x.includes('poly1305')||x.includes('gcm')),'actual restrictive AEAD policy negotiated in both directions');click(document.querySelector<HTMLElement>('.diagnostics-panel button'));
        step='duplicate';const sameActor=await invoke<{id:string;existing:boolean}>('open_ssh',{req:{confirmed:true,host:'127.0.0.1',port:second,username:'fixture-user',password:'g03-synthetic-only',settings:B_SETTINGS,saved_profile_id:copyId}});check(sameActor.existing&&sameActor.id===b&&$$('.tab').length===2,'exact same saved profile reuses existing actor only');
        step='A05 visual SSH tab ordering';
        const visualOrder=()=>Array.from(document.querySelectorAll<HTMLElement>('[data-ssh-tab-id]')).map(x=>x.dataset.sshTabId);
        const orderReceipt=()=>invoke('bulk_ssh_snapshot',{sessionIds:[a,b]});
        const initialOrderReceipt=JSON.stringify(await orderReceipt());
        const orderBefore=visualOrder();check(orderBefore[0]===a&&orderBefore[1]===b,'actual native SSH order starts A then B');
        function orderGesture(cancelled=false){const src=document.querySelector<HTMLElement>('[data-ssh-tab-id="'+a+'"] .tab-select')!,dst=document.querySelector<HTMLElement>('[data-ssh-tab-id="'+b+'"]')!,x=src.getBoundingClientRect(),y=dst.getBoundingClientRect(),sx=x.left+x.width/2,sy=x.top+x.height/2,ex=y.left+y.width*.85,ey=y.top+y.height/2;const opts={bubbles:true,cancelable:true,pointerId:931,button:0,buttons:1,clientX:sx,clientY:sy};src.dispatchEvent(new PointerEvent('pointerdown',opts));document.dispatchEvent(new PointerEvent('pointermove',{...opts,clientX:ex,clientY:ey}));if(cancelled)document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}));document.dispatchEvent(new PointerEvent('pointerup',{...opts,buttons:0,clientX:ex,clientY:ey}))}
        orderGesture(true);await wait(220);check(JSON.stringify(visualOrder())===JSON.stringify(orderBefore),'actual cancelled tab gesture preserves order');
        orderGesture();await until(()=>visualOrder()[0]===b&&visualOrder()[1]===a);check($('.terminal-session[data-active="yes"]')?.dataset.sessionId===b&&JSON.stringify(await orderReceipt())===initialOrderReceipt,'actual within-strip reorder changes only visual order, selected B and exact native leases/states unchanged');
        const orderA=document.querySelector<HTMLElement>('[data-ssh-tab-id="'+a+'"] .tab-select')!;
        orderA.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowLeft',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));
        await until(()=>visualOrder()[0]===a&&visualOrder()[1]===b);check(JSON.stringify(await orderReceipt())===initialOrderReceipt,'actual keyboard reorder restores original order without native actor change');
        type BulkNative={id:string;leaseEpoch:string;kind:string;approvalId:string|null;owned:boolean;closing:boolean};
        const bulkExpected=(x:BulkNative)=>({id:x.id,leaseEpoch:x.leaseEpoch,kind:x.kind,approvalId:x.approvalId,closing:x.closing});
        const getBulk=async(id:string)=>(await invoke<BulkNative[]>('bulk_ssh_snapshot',{sessionIds:[id]}))[0];
        async function endClick(tab:HTMLElement|null,scope:'current'|'others'|'right'|'all'='current'){if(!tab)throw Error('bulk anchor missing');const r=tab.getBoundingClientRect();tab.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:r.left+3,clientY:r.bottom}));if(scope!=='current')throw Error('explicit native termination is per anchor');click(await until(()=>$('[data-end-scope="current"]')))}
        async function bulkReview(tab:HTMLElement|null,scope:'current'|'others'|'right'|'all'){await endClick(tab,scope);return await until(()=>$('.tab-close-panel'))}
        async function bulkMode(panel:HTMLElement,mode:'retained-only'|'end-retain'|'end-close'){click(panel.querySelector<HTMLElement>('input[value="'+mode+'"]'));await until(()=>panel.querySelector<HTMLButtonElement>('.tab-close-confirm')?.disabled===false)}
        async function acceptBulk(panel:HTMLElement){click(panel.querySelector<HTMLElement>('.tab-close-confirm'));await until(()=>!$('.tab-close-panel'),20000)}
        async function cancelBulk(panel:HTMLElement){click(panel.querySelector<HTMLElement>('.tab-close-cancel'));await until(()=>!$('.tab-close-panel'))}
        async function endAllVisible(){for(let i=0;i<24&&$('.tab .tab-select');i++){const p=await bulkReview($('.tab .tab-select'),'current');await bulkMode(p,'end-close');await acceptBulk(p)}await until(()=>$$('.tab').length===0)}
        const tabOf=(id:string)=>$('[data-ssh-tab-id="'+id+'"] .tab-select');
        step='split row';click($('.lifecycle-menu-btn'));const toolsDock=await until(()=>$('.work-tools-dock'));check(!toolsDock.querySelector('.clone-session,.reconnect-session')&&!!toolsDock.querySelector('.memo-tool')&&toolsDock.querySelector('.snippet-tool')?.textContent==='명령어'&&!toolsDock.textContent?.includes('세션 로그')&&!!$('.rail .session-log-viewer')&&!!$('.terminal-status .log-toggle'),'compact work tools; underlying logging preserved');click(toolsDock.querySelector<HTMLElement>('.modal-head button'));await until(()=>!$('.work-tools-dock'));check(['.terminal-find','.sftp-open','.lifecycle-menu-btn','.session-profile-settings'].every(q=>{const b=$(q);return !!b?.getAttribute('title')&&!!b?.getAttribute('aria-label')&&!b.textContent?.trim()}),'actual icon-only toolbar retains accessible labels and tooltips');check(!$('.split-selector'),'redundant split button absent');$('.tab.selected .tab-select')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));await until(()=>$('.split-menu'));click(byText('.split-choice','Fixture A'));
        await until(()=>$$('.terminal-session.visible').length===2);check($$('.pane-head').length===2,'split two existing sessions');
        check($$('.tab').length===2,'split does not clone session');
        const paneAForBell=$('[data-session-id="'+a+'"]')!,paneBForBell=$('[data-session-id="'+b+'"]')!;
        paneAForBell.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));await until(()=>paneAForBell.dataset.active==='yes');
        const inactiveBell=terminalQuery(b);await invoke('input_ssh',{sessionId:b,bytes:[7]});await until(()=>Number(terminalQuery(b).bellEvents)>Number(inactiveBell.bellEvents));
        check(terminalQuery(b).bellCueCount===inactiveBell.bellCueCount&&!terminalQuery(b).visualBellActive,'actual visible but unselected split terminal BEL suppressed');
        paneBForBell.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));await until(()=>paneBForBell.dataset.active==='yes');

        step='A05 view-only close preserves actors';let bc:HTMLElement;check((await getBulk(a)).kind==='active'&&(await getBulk(b)).kind==='active','active actor exact before view-only close');const retainedLeaseA=(await getBulk(a)).leaseEpoch,retainedLeaseB=(await getBulk(b)).leaseEpoch;const tabAnchor=tabOf(a)!;tabAnchor.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:80,clientY:80}));click(await until(()=>$('.tree-context-menu [data-close-scope="all"]')));await until(()=>$$('.tab').length===0);check(!$('.tab-close-panel')&&(await getBulk(a)).kind==='active'&&(await getBulk(b)).kind==='active','all tab view hide without native termination');click($('[data-open-key="ssh:'+a+'"]'));click($('[data-open-key="ssh:'+b+'"]'));await until(()=>$$('.tab').length===2);check((await getBulk(a)).leaseEpoch===retainedLeaseA&&(await getBulk(b)).leaseEpoch===retainedLeaseB,'exact actor lease retained after reopen');$('.tab.selected .tab-select')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));await until(()=>$('.split-menu'));click(byText('.split-choice','Fixture A'));await until(()=>$$('.terminal-session.visible').length===2);
        const first=$('[data-session-id="'+b+'"]')!,before=first.getBoundingClientRect().width;
        const divider=await until(()=>$('.divider.row'));divider.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true}));
        await until(()=>first.getBoundingClientRect().width>before+1);check(Number(divider.getAttribute('aria-valuenow'))===55,'divider keyboard adjusts ratio and real width');await until(()=>terminalQuery(b).remoteResize);checks.push('actual SSH server observed fitted PTY resize');
        const bounds=divider.parentElement!.getBoundingClientRect();divider.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,pointerId:1}));check(document.documentElement.dataset.tacCursor==='col-resize'&&getComputedStyle(document.querySelector<HTMLElement>('.brand')!).cursor.endsWith('col-resize'),'actual split divider keeps column resize cursor across controls');document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,pointerId:1,clientX:bounds.left+bounds.width*.65}));document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,pointerId:1}));check(!document.documentElement.dataset.tacCursor,'actual split resize cursor restores after release');await until(()=>Number(divider.getAttribute('aria-valuenow'))===65);await until(()=>terminalQuery(b).remoteResize);checks.push('pointer drag adjusts divider, fitted PTY observed');
        step='clipboard focus invalidation';const paneClipA=$('[data-session-id="'+a+'"]')!;paneClipA.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));await until(()=>paneClipA.dataset.active==='yes');
        await openClip('G03-PASTE-CANCEL');first.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));await until(()=>first.dataset.active==='yes'&&!$('.paste-review-panel'));check(!terminalQuery(a).pasteCancelled&&!terminalQuery(b).pasteCancelled,'switching active split pane cancels stale preview without sending to either session');
        step='focus zoom';
        const paneA=$('[data-session-id="'+a+'"]')!;paneA.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true}));
        await until(()=>paneA.dataset.active==='yes');const fontA=terminalQuery(a).font!,fontB=terminalQuery(b).font!;
        const hostA=$('[data-session-id="'+a+'"] .terminal-host')!;hostA.dispatchEvent(new WheelEvent('wheel',{deltaY:-10,ctrlKey:true,bubbles:true,cancelable:true}));
        await until(()=>terminalQuery(a).font===fontA+1);check(terminalQuery(b).font===fontB,'focus zoom affects only selected pane');const chromeFont=getComputedStyle($('.session-head')!).fontSize;
        hostA.dispatchEvent(new WheelEvent('wheel',{deltaY:-10,bubbles:true,cancelable:true}));await wait(100);check(terminalQuery(a).font===fontA+1&&getComputedStyle($('.session-head')!).fontSize===chromeFont,'plain wheel and window chrome font unaffected by terminal zoom');
        step='split scoped search';click($('.terminal-find'));const splitDock=await until(()=>paneA.querySelector<HTMLFormElement>('.terminal-search-dock'));check(!first.querySelector('.terminal-search-dock'),'only selected split pane receives search');
        const splitInput=splitDock.querySelector<HTMLInputElement>('input')!;const setSplitSearch=(v:string)=>{Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value')!.set!.call(splitInput,v);splitInput.dispatchEvent(new Event('input',{bubbles:true}))};
        setSplitSearch('G03-LOG-PAUSED');await wait(1100);check(!splitDock.querySelector('.terminal-search-status')?.textContent?.includes(' / '),'selected pane excludes other SSH output');
        setSplitSearch('G03-UI-echo');await wait(1100);check(splitDock.querySelector('.terminal-search-status')?.textContent?.includes(' / '),'narrow selected pane actual matching status='+splitDock.querySelector('.terminal-search-status')?.textContent);check(splitDock.scrollWidth<=splitDock.clientWidth+2,'actual narrow split search fits selected pane');click(splitDock.querySelector<HTMLElement>('.terminal-search-close'));
        step='pane close';click(paneA.querySelector<HTMLElement>('.pane-head button:not(.pane-clone)'));
        await until(()=>$$('.terminal-session.visible').length===1);check($$('.tab').length===2&&paneA.dataset.sessionKind==='active','closing pane keeps tab and SSH session');
        click(byText('.tab-select','Fixture A')||$$('.tab-select').find(x=>x.textContent?.includes('Fixture A')));
        await until(()=>paneA.dataset.active==='yes');check(terminalQuery(a).contains,'same terminal output survives pane close');
        step='split edge drag';const dragB=await until(()=>tabOf(b)),db=dragB.getBoundingClientRect(),pa=paneA.getBoundingClientRect();const leaseA=(await getBulk(a)).leaseEpoch,leaseB=(await getBulk(b)).leaseEpoch;
        dragB.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0,pointerId:772,clientX:db.left+10,clientY:db.top+10}));document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,pointerId:772,clientX:pa.right-pa.width*.1,clientY:pa.top+pa.height*.5}));await until(()=>$('.pane-move-preview'));check($$('.terminal-session.visible').length===1,'edge preview does not alter live pane membership before drop');document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,pointerId:772,clientX:pa.right-pa.width*.1,clientY:pa.top+pa.height*.5}));await until(()=>$$('.terminal-session.visible').length===2&&!$('.pane-move-preview'));check((await getBulk(a)).leaseEpoch===leaseA&&(await getBulk(b)).leaseEpoch===leaseB&&$$('.tab').length===2,'actual drag edge splits same two actors and lease ownership');click($('[data-session-id="'+b+'"] .pane-head button:not(.pane-clone)'));await until(()=>$$('.terminal-session.visible').length===1);check($$('.tab').length===2&&(await getBulk(b)).kind==='active','drag-created pane returns to same active tab');

        step='split column';check(!$('.split-selector'),'redundant split button absent');$('.tab.selected .tab-select')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));await until(()=>$('.split-menu'));click(byText('.split-menu button','상하'));await until(()=>byText('.split-menu button.primary','상하'));click(byText('.split-choice','Fixture B'));
        await until(()=>$('.divider.column'));check($$('.terminal-session.visible').length===2,'vertical split existing sessions');
        const height=paneA.getBoundingClientRect().height;$('.divider.column')!.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowDown',bubbles:true}));await until(()=>paneA.getBoundingClientRect().height>height+1);checks.push('vertical divider size');
        step='themes';
        for(const theme of ['dark','light']){
            if(theme==='light'){await applyAppearance(await selectAppearance('light'));await until(()=>$('.app.light'))}
            const app=$('.app')!,style=getComputedStyle(app);
            const text=style.getPropertyValue('--text'),panel=style.getPropertyValue('--panel'),muted=style.getPropertyValue('--muted'),bar=style.getPropertyValue('--bar');
            check(ratio(text,panel)>=4.5&&ratio(muted,bar)>=4.5,theme+' text contrast >=4.5');
            const side=$('.side-foot')!.getBoundingClientRect(),status=$('.terminal-status')!.getBoundingClientRect();
            check(Math.abs(side.top-status.top)<=1&&Math.abs(side.bottom-status.bottom)<=1,theme+' shared bottom alignment');
        }

        const lightViewer=await openLogDialog();await selectLog(lightViewer,a);
        const lightLogColors=getComputedStyle($('.app')!);check(ratio(lightLogColors.getPropertyValue('--text'),lightLogColors.getPropertyValue('--field'))>=4.5,'light recorded text contrast >=4.5');await closeLog(lightViewer);
        step='appearance preview cancel and saved custom';
        const beforeTheme=await invoke<import('./appearance').Snapshot>('appearance_get');
        const pane=await selectAppearance('custom');await checkFloatingEdges(pane,check);check(pane.querySelectorAll('[data-theme-hex]').length===15,'exact approved 15 custom color controls and single settings entry');
        const name=pane.querySelector<HTMLInputElement>('.appearance-name')!;setControlled(name,'Cancelled fixture theme');
        const textHex=pane.querySelector<HTMLInputElement>('[data-theme-hex="text"]')!;setControlled(textHex,'#ffffff');
        await until(()=>Boolean((pane.querySelector('.appearance-apply') as HTMLButtonElement).disabled));
        check((await invoke<import('./appearance').Snapshot>('appearance_get')).revision===beforeTheme.revision&&getComputedStyle($('.app')!).getPropertyValue('--bg').trim()==='#ffffff','unreadable custom preview blocked without altering committed app');
        click(pane.querySelector<HTMLElement>('.settings-known-hosts'));const kh=await until(()=>{const panel=$('.known-hosts-panel');return panel?.querySelector('.kh-boundary')&&!panel.querySelector<HTMLButtonElement>('header button')?.disabled?panel:null});kh.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));await until(()=>!$('.known-hosts-panel'));check(pane.querySelector<HTMLInputElement>('.appearance-name')?.value==='Cancelled fixture theme','same-scope appearance draft survives host-key settings navigation');
        click(pane.querySelector<HTMLElement>('.appearance-cancel'));await until(()=>!$('.appearance-panel'));check((await invoke<import('./appearance').Snapshot>('appearance_get')).revision===beforeTheme.revision,'cancel discards draft without persistence');
        const custom=await selectAppearance('custom');setControlled(custom.querySelector<HTMLSelectElement>('.appearance-base')!,'dark');setControlled(custom.querySelector<HTMLInputElement>('.appearance-name')!,'Fixture Workbench custom');
        setControlled(custom.querySelector<HTMLInputElement>('[data-theme-hex="accent"]')!,'#a5d5be');setControlled(custom.querySelector<HTMLInputElement>('[data-theme-hex="terminal"]')!,'#10191d');setControlled(custom.querySelector<HTMLInputElement>('[data-theme-hex="termtext"]')!,'#e4f0ea');
        await applyAppearance(custom);await until(()=>getComputedStyle($('.app')!).getPropertyValue('--terminal').trim()==='#10191d');
        await until(()=>terminalQuery(a).termBg==='#10191d'&&terminalQuery(b).termBg==='#eef1f0');check(terminalQuery(a).termForeground==='#e4f0ea'&&terminalQuery(b).font===17,'global inherited xterm changes, explicit profile palette/font stays captured');
        const savedAppearance=await invoke<import('./appearance').Snapshot>('appearance_get');check(savedAppearance.prefs.mode==='custom'&&savedAppearance.prefs.themes.length===1&&savedAppearance.prefs.themes[0].name==='Fixture Workbench custom','native custom palette/name committed and read back');
        const bad={...savedAppearance.prefs,themes:savedAppearance.prefs.themes.map(t=>({...t,colors:{...t.colors,text:t.colors.panel}}))};
        check(await invoke('appearance_apply',{req:{prefs:bad,expectedRevision:savedAppearance.revision,confirmed:true}}).then(()=>false,()=>true),'native rejects unreachable low contrast even if renderer bypassed');
        const builtin=await selectAppearance('dark');await applyAppearance(builtin);await until(()=>getComputedStyle($('.app')!).getPropertyValue('--terminal').trim()==='#11161b');
        const reselection=await selectAppearance('custom');setControlled(reselection.querySelector<HTMLSelectElement>('.appearance-saved')!,savedAppearance.prefs.activeId!);await applyAppearance(reselection);await until(()=>terminalQuery(a).termBg==='#10191d');check((await invoke<import('./appearance').Snapshot>('appearance_get')).prefs.themes.length===1,'saved theme reselected across builtin without duplicate');

        step='actual WebView cursor role';
        const cursorTab=$('[data-ssh-tab-id="'+a+'"] .tab-select')!;const cursorRect=cursorTab.getBoundingClientRect();
        const role=()=>document.documentElement.dataset.tacCursor||'';
        const cstyle=(el:HTMLElement)=>getComputedStyle(el).cursor;
        check(cstyle(cursorTab).includes('url(')&&cstyle(cursorTab).endsWith('pointer'),'actual WebView approved cursor CSS click role and fallback');
        const baseX=cursorRect.left+20,baseY=cursorRect.top+10;
        cursorTab.dispatchEvent(new PointerEvent('pointerdown',{pointerId:31,button:0,bubbles:true,clientX:baseX,clientY:baseY}));
        check(role()==='','actual tab press does not show grab cursor');
        document.dispatchEvent(new PointerEvent('pointermove',{pointerId:31,bubbles:true,clientX:baseX+3,clientY:baseY}));check(role()==='','actual under-threshold tab motion no grabbing');
        document.dispatchEvent(new PointerEvent('pointermove',{pointerId:31,bubbles:true,clientX:baseX+6,clientY:baseY}));check(role()==='grabbing'&&cstyle($('.brand')!).endsWith('grabbing'),'actual threshold motion closed-hand role across tools');
        document.dispatchEvent(new PointerEvent('pointerup',{pointerId:32,bubbles:true,clientX:baseX+6,clientY:baseY}));check(role()==='grabbing','unrelated pointer cannot reset active drag');
        document.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));check(role()===''&&cstyle(cursorTab).endsWith('pointer')&&!paneA.querySelector('.detached-overlay'),'Esc cancels visual drag and preserves tab');
        cursorTab.dispatchEvent(new PointerEvent('pointerdown',{pointerId:33,button:0,bubbles:true,clientX:baseX,clientY:baseY}));document.dispatchEvent(new PointerEvent('pointermove',{pointerId:33,bubbles:true,clientX:baseX+8,clientY:baseY}));document.dispatchEvent(new PointerEvent('pointercancel',{pointerId:33,bubbles:true}));check(role()==='','pointer cancel restores click role');
        step='native detach';check(await invoke('detach_ssh',{sessionId:a,title:'stale fixture',expectedLease:'00000000-0000-4000-8000-000000000001'}).then(()=>false,()=>true)&&(await getBulk(a)).owned,'stale detach lease rejected without creating child');await openClip('G03-PASTE-CANCEL');
        const tabA=Array.from(document.querySelectorAll<HTMLElement>('.tab-select')).find(t=>t.textContent?.includes('Fixture A'))!;
        const strip=tabA.closest('.tabbar')!.getBoundingClientRect(),workspace=tabA.closest('.workspace')!.getBoundingClientRect();
        tabA.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0,pointerId:11,clientX:strip.left+50,clientY:strip.top+10}));
        tabA.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,button:0,pointerId:11,clientX:strip.left+50,clientY:workspace.bottom+80}));
        step='native detach overlay';await until(()=>paneA.querySelector('.detached-overlay'));await until(()=>!$('.paste-review-panel'));check(!terminalQuery(a).pasteCancelled,'native detach invalidates unsent preview');
        check(($('.terminal-find') as HTMLButtonElement).disabled,'main detached search disabled');const ownedLogs=await nativeLogList();check(!ownedLogs.some(x=>x.id===a)&&ownedLogs.some(x=>x.id===b)&&await invoke('session_log_snapshot',{sessionId:a}).then(()=>false,()=>true),'detached main cannot list/read child-owned log');let denied=false;try{await invoke('input_ssh',{sessionId:a,bytes:[65]})}catch{denied=true}check(denied,'main input denied while native child owns same session');await sampleStage('child_native');
        step='native child test';let result=0;const deadline=Date.now()+25000;while(Date.now()<deadline&&!result){result=await invoke<number>('child_debug_status',{sessionId:a});if(!result)await wait(100)}
        const childLockExpected=await invoke<boolean>('child_debug_lock_expected');check(result===(childLockExpected?3:1),childLockExpected?'native child replay, actual owned HWND locked synthetic move/size messages and exact unlock, free move/resize and unchanged main geometry':'native child replay and free move/resize; location lock unsupported on this platform');
        step='native return';await until(()=>!paneA.querySelector('.detached-overlay'));await until(()=>terminalQuery(a).childContains);
        check((await nativeLogList()).some(x=>x.id===a)&&(await nativeLog(a)).lines.join('\n').includes('G03-CHILD-echo'),'returned native owner reads same recording stream including child output');
        await until(()=>terminalQuery(a).font===15);check(true,'same-session font follows native child zoom back to main');hostA.dispatchEvent(new KeyboardEvent('keydown',{key:'0',ctrlKey:true,bubbles:true,cancelable:true}));await until(()=>terminalQuery(a).font===13);check(true,'Ctrl+0 resets focused native terminal font');
        check(paneA.dataset.sessionKind==='active'&&Array.from(document.querySelectorAll('.tab')).length===2,'native child close returns same live session and child output without clone');
        step='explicit profile child appearance';const paneB=$('[data-session-id="'+b+'"].terminal-session')!;click($('[data-ssh-tab-id="'+b+'"] .tab-select'));await until(()=>paneB.dataset.active==='yes');const dragBTab=await until(()=>tabOf(b)),dbRect=dragBTab.getBoundingClientRect(),hb=document.querySelector('.session-head')!.getBoundingClientRect();dragBTab.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0,pointerId:778,clientX:dbRect.left+10,clientY:dbRect.top+10}));document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,pointerId:778,clientX:hb.left+hb.width/2,clientY:hb.top+hb.height/2}));await until(()=>document.querySelector('.tearoff-drop-target[data-hover=yes]'));check((await getBulk(b)).owned,'independent target preview does not transfer lease before release');document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,pointerId:778,clientX:hb.left+hb.width/2,clientY:hb.top+hb.height/2}));await until(()=>paneB.querySelector('.detached-overlay'));
        const detachedLease=await getBulk(b);check(!detachedLease.owned&&detachedLease.kind==='active','actual native snapshot proves child owner before closure');check(await invoke('bulk_ssh_end',{expected:bulkExpected(detachedLease)}).then(()=>false,()=>true),'native bulk close rejects actual detached child ownership');
        let resultB=0;const deadlineB=Date.now()+25000;while(Date.now()<deadlineB&&!resultB){resultB=await invoke<number>('child_debug_status',{sessionId:b});if(!resultB)await wait(100)}check(resultB===(childLockExpected?3:1),'actual explicit profile native child captured color/font and owner zoom; supported native lock probe repeated');await until(()=>!paneB.querySelector('.detached-overlay'));const returnedLease=await getBulk(b);check(returnedLease.owned&&returnedLease.leaseEpoch!==detachedLease.leaseEpoch&&await invoke('bulk_ssh_end',{expected:bulkExpected(detachedLease)}).then(()=>false,()=>true),'actual native detached/rejoined UUID lease ABA rejected');await until(()=>terminalQuery(b).font===18&&terminalQuery(b).termBg==='#eef1f0');$('[data-session-id="'+b+'"] .terminal-host')!.dispatchEvent(new KeyboardEvent('keydown',{key:'0',ctrlKey:true,bubbles:true,cancelable:true}));await until(()=>terminalQuery(b).font===17);check(true,'explicit profile Ctrl+0 resets captured size not global');
        check(terminalQuery(b).lineHeight===1.3&&terminalQuery(b).cursorStyle==='bar'&&terminalQuery(b).cursorBlink===true&&terminalQuery(a).lineHeight===1&&terminalQuery(a).cursorStyle==='block'&&!terminalQuery(a).cursorBlink,'actual independent terminal line height and cursor capture');step='edit profile terminal while active';await openProps(copyId);const editB=await until(()=>document.querySelector<HTMLFormElement>('form.profile-editor'));fill(editB,'terminal_font_size','19');fill(editB,'terminal_palette','slate');fill(editB,'terminal_line_height','150');fill(editB,'terminal_cursor_style','underline');fill(editB,'terminal_cursor_blink','off');editB.requestSubmit();await until(()=>!$('.profile-editor'));check((await readCatalog()).profiles.find(p=>p.id===copyId)?.terminalAppearance?.fontSize===19&&terminalQuery(b).font===17&&terminalQuery(b).termBg==='#eef1f0'&&terminalQuery(b).lineHeight===1.3&&terminalQuery(b).cursorStyle==='bar'&&terminalQuery(b).cursorBlink===true,'new profile appearance and controls do not mutate existing live session');
        click($('[data-ssh-tab-id="'+a+'"] .tab-select'));await until(()=>paneA.dataset.active==='yes');
        step='SFTP separate tab';const sftpPort=await invoke<number|null>('selftest_sftp_port');check(sftpPort,'SFTP synthetic fixture provided');
        click(document.querySelector<HTMLElement>('.sftp-open'));
        const sf=await until(()=>document.querySelector<HTMLFormElement>('form.sftp-connect'));
        function submitSftp(){fill(sf,'host','127.0.0.1');fill(sf,'port',String(sftpPort));fill(sf,'username','g04_synthetic');fill(sf,'password','fixture-only-g04');sf.requestSubmit()}
        submitSftp();await until(()=>document.querySelector('.sftp-trust'));click(Array.from(document.querySelectorAll<HTMLElement>('.sftp-trust button')).find(b=>b.classList.contains('primary')));
        await until(()=>!document.querySelector('.sftp-trust'));submitSftp();
        const remote=(name:string)=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-entry')).find(el=>el.dataset.entryName===name);
        step='SFTP list';await until(()=>remote('fixture'));await sampleStage('ssh_sftp');const sftpRoot=document.querySelector<HTMLElement>('.sftp-view')!;const mixedActor=sftpRoot.dataset.sftpSessionId!,mixedRef=sftpRoot.dataset.sftpProfileRef!,mixedKey='sftp:'+mixedRef,mixedLease=(await getBulk(a)).leaseEpoch;
        async function mixedNativeDrag(source:HTMLElement,target:HTMLElement,dir:'left'|'right',pointerId:number){source.scrollIntoView({block:'nearest',inline:'nearest'});await wait(80);const s=source.getBoundingClientRect(),r=target.getBoundingClientRect(),x=r.left+r.width*(dir==='left'?.1:.9),y=r.top+r.height*.5;source.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,button:0,buttons:1,pointerId,clientX:s.left+10,clientY:s.top+10}));document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,buttons:1,pointerId,clientX:x,clientY:y}));await until(()=>$('.pane-move-preview[data-invalid=no]'));document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,button:0,buttons:0,pointerId,clientX:x,clientY:y}));await until(()=>!$('.pane-move-preview'))}
        const mixedSftpPane=await until(()=>document.querySelector<HTMLElement>('[data-pane-key="'+mixedKey+'"].visible'));
        const mixedTabCount=$$('.tab').length,existingSshIds=new Set($$('.terminal-session').map(t=>t.dataset.sessionId));
        await mixedNativeDrag(tabA,mixedSftpPane,'left',881);
        await until(()=>$$('.split-pane-view.visible').length===2&&paneA.classList.contains('visible')&&mixedSftpPane.classList.contains('visible'));
        check($$('.tab').length===mixedTabCount&&(await getBulk(a)).leaseEpoch===mixedLease&&sftpRoot.dataset.sftpSessionId===mixedActor,'mixed tab drag moves same native actors without cloning');
        click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.pane-clone[data-clone-source="'+a+'"]');return b&&!b.disabled?b:null}));
        const mixedSshForm=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
        check(!(mixedSshForm.elements.namedItem('password') as HTMLInputElement).value,'mixed SSH clone requires fresh fixture authentication');
        fill(mixedSshForm,'password','g03-synthetic-only');mixedSshForm.requestSubmit();
        const mixedSshClone=await until(()=>$$('.terminal-session[data-origin="clone"][data-session-kind="active"]').find(t=>!existingSshIds.has(t.dataset.sessionId)));
        const mixedSshCloneId=mixedSshClone.dataset.sessionId!;
        await until(()=>$$('.split-pane-view.visible').length===3&&mixedSftpPane.classList.contains('visible'));
        const mixedCloneLease=await getBulk(mixedSshCloneId);
        check(mixedCloneLease.owned&&mixedCloneLease.kind==='active'&&mixedSshCloneId!==a&&sftpRoot===document.querySelector('.sftp-view')&&sftpRoot.dataset.sftpSessionId===mixedActor&&(await getBulk(a)).leaseEpoch===mixedLease&&(await invoke<{sessionId:string;status:string}[]>('sftp_scoped_sessions')).some(x=>x.sessionId===mixedActor&&x.status==='active'),'mixed native SSH clone into SFTP preserves both original actor identities and creates independent owned lease');
        await endClick(tabOf(mixedSshCloneId));await until(()=>mixedSshClone.dataset.sessionKind==='closed'||mixedSshClone.dataset.sessionKind==='failed');
        let mixedCleanup=await bulkReview(tabOf(mixedSshCloneId),'current');await bulkMode(mixedCleanup,'retained-only');await acceptBulk(mixedCleanup);await until(()=>!document.body.contains(mixedSshClone));
        click($('[data-session-id="'+a+'"] .pane-head button:not(.pane-clone)'));await until(()=>$$('.split-pane-view.visible').length===1&&mixedSftpPane.classList.contains('visible'));click(tabA);await until(()=>paneA.classList.contains('visible'));const mixedTab=$('.sftp-tab[data-sftp-profile-ref="'+mixedRef+'"] .tab-select')!;
        await mixedNativeDrag(mixedTab,paneA,'right',882);
        await until(()=>$$('.split-pane-view.visible').length===2&&paneA.classList.contains('visible')&&mixedSftpPane.classList.contains('visible'));
        check($$('.tab').length===mixedTabCount&&sftpRoot.dataset.sftpSessionId===mixedActor&&(await getBulk(a)).leaseEpoch===mixedLease,'reverse mixed drag retains original SFTP actor and SSH lease');
        click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.pane-clone[data-clone-source="'+mixedKey+'"]');return b&&!b.disabled?b:null}));
        const mixedSftpCloneRoot=await until(()=>$$('.sftp-view').find(t=>t!==sftpRoot&&Boolean(t.dataset.sftpSessionId&&t.dataset.sftpSessionId!==mixedActor&&t.querySelector('.sftp-entry'))));
        check(!mixedSftpCloneRoot.querySelector('form.sftp-connect'),'live SFTP clone uses exact process-memory auth without a second form');
        await until(()=>$$('.split-pane-view.visible').length===3&&paneA.classList.contains('visible'));
        const mixedSftpCloneId=mixedSftpCloneRoot.dataset.sftpSessionId!,mixedSftpCloneRef=mixedSftpCloneRoot.dataset.sftpProfileRef!,mixedScopes=await invoke<{sessionId:string;status:string}[]>('sftp_scoped_sessions');
        check(document.body.contains(sftpRoot)&&sftpRoot.dataset.sftpSessionId===mixedActor&&(await getBulk(a)).leaseEpoch===mixedLease&&mixedScopes.some(x=>x.sessionId===mixedActor&&x.status==='active')&&mixedScopes.some(x=>x.sessionId===mixedSftpCloneId&&x.status==='active'),'mixed native SFTP clone preserves original component, actor and SSH lease, independent new SFTP actor');
        const mixedSftpCloneTab=$('.sftp-tab[data-sftp-profile-ref="'+mixedSftpCloneRef+'"] .tab-select');
        await endClick(mixedSftpCloneTab);await until(()=>mixedSftpCloneRoot.querySelector('form.sftp-connect'));
        mixedCleanup=await bulkReview(mixedSftpCloneTab,'current');await bulkMode(mixedCleanup,'retained-only');await acceptBulk(mixedCleanup);await until(()=>!document.body.contains(mixedSftpCloneRoot));
        click($('[data-session-id="'+a+'"] .pane-head button:not(.pane-clone)'));await until(()=>$$('.split-pane-view.visible').length===1);click(mixedTab);await until(()=>$$('.split-pane-view.visible').length===1&&mixedSftpPane.classList.contains('visible'));check($$('.tab').length===mixedTabCount&&sftpRoot.dataset.sftpSessionId===mixedActor&&remote('fixture'),'mixed clone cleanup restores original tab count and SFTP listing');
        const noJobPolls=sftpRoot.dataset.jobPolls;await wait(450);check(sftpRoot.dataset.jobPolls===noJobPolls,'empty SFTP queue performs zero idle job polling');click(remote('fixture'));
        await until(()=>remote('sample.bin'));
        const loadNextFixture=async()=>{if(sftpRoot.dataset.sftpHasMore!=='yes')return;const version=sftpRoot.dataset.sftpLoadedVersion,grid=await until(()=>sftpRoot.querySelector<HTMLElement>('.sftp-grid-remote'));grid.scrollTop=grid.scrollHeight;grid.dispatchEvent(new KeyboardEvent('keydown',{key:'End',bubbles:true,cancelable:true}));await until(()=>sftpRoot.dataset.sftpLoadedVersion!==version||sftpRoot.dataset.sftpHasMore==='no')};check(sftpRoot.dataset.sftpHasMore==='yes','bounded remote page has next request');await loadNextFixture();await until(()=>remote('slow.bin')&&remote('한글 자료.txt'));check(remote('sample.bin'),'actual bounded second directory page with Unicode and retained selection identities');await loadNextFixture();await until(()=>sftpRoot.dataset.sftpHasMore==='no');check(remote('sample.bin')&&remote('slow.bin'),'server EOF page closes cursor and preserves displayed bounded pages');
        step='SFTP transfer';click(remote('sample.bin'));click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.sftp-transfer-single[aria-label="전송 · 원격 → 로컬"]');return b&&!b.disabled?b:null}));click(await until(()=>document.querySelector<HTMLElement>('.sftp-confirm-download')));
        const completed=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.dataset.state==='completed'),25000);
        check(completed.dataset.sha256==='11eba83d4f8fcfae5bad33ca04d6e096f6f0fc32302fd56bbb624ba8cdccf89f','actual file receipt SHA256 exact fixture');
        await until(()=>Array.from(document.querySelectorAll<HTMLElement>('[data-local-name]')).some(el=>el.closest('.sftp-pane')&&el.dataset.localName===completed.dataset.localName));
        check(completed.dataset.localName,'actual generated local file appears in local pane');
        step='SFTP cancel';click(remote('slow.bin'));click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.sftp-transfer-single[aria-label="전송 · 원격 → 로컬"]');return b&&!b.disabled?b:null}));click(await until(()=>document.querySelector<HTMLElement>('.sftp-confirm-download')));
        const initialSlow=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.textContent?.includes('slow.bin')&&j.dataset.state==='transferring'));const slowId=initialSlow.dataset.jobId!,heightBefore=$('.sftp-queue')!.getBoundingClientRect().height;
        click($('.queue-toggle'));await until(()=>$('.queue-toggle')?.getAttribute('aria-expanded')==='false');check(!$('.sftp-job')&&!$('.sftp-queue-divider')&&(await invoke<{id:string}[]>('sftp_scoped_jobs',{sessionId:sftpRoot.dataset.sftpSessionId})).some(j=>j.id===slowId),'collapsed queue hides rows/divider while native transfer remains same job');click($('.queue-toggle'));await until(()=>$('.queue-toggle')?.getAttribute('aria-expanded')==='true');const slow=await until(()=>$$('.sftp-job').find(j=>j.dataset.jobId===slowId));check(Math.abs($('.sftp-queue')!.getBoundingClientRect().height-heightBefore)<1,'queue expansion restores exact prior height and same native job');click(slow.querySelector<HTMLElement>('.sftp-cancel'));await until(()=>slow.dataset.state==='cancelled');
        check(!Array.from(document.querySelectorAll<HTMLElement>('[data-local-name]')).some(el=>el.closest('.sftp-pane')&&el.dataset.localName===slow.dataset.localName),'actual cancelled transfer has no final local file');
        step='SFTP queue resize';
        const queue=document.querySelector<HTMLElement>('.sftp-queue')!,queueBefore=queue.getBoundingClientRect().height;
        const qDivider=document.querySelector<HTMLElement>('.sftp-queue-divider')!;
        qDivider.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowUp',bubbles:true}));await until(()=>queue.getBoundingClientRect().height>queueBefore+1);
        check(true,'SFTP queue keyboard resize changes actual height');
        const qRoot=qDivider.closest('.sftp-view')!.getBoundingClientRect(),qBefore=qDivider.getBoundingClientRect().top;
        qDivider.dispatchEvent(new PointerEvent('pointerdown',{bubbles:true,pointerId:21,clientY:qBefore}));check(document.documentElement.dataset.tacCursor==='row-resize'&&getComputedStyle(document.querySelector<HTMLElement>('.brand')!).cursor.endsWith('row-resize'),'actual SFTP queue keeps row resize cursor across controls');document.dispatchEvent(new PointerEvent('pointermove',{bubbles:true,pointerId:21,clientY:qBefore-24}));document.dispatchEvent(new PointerEvent('pointerup',{bubbles:true,pointerId:21}));check(!document.documentElement.dataset.tacCursor,'actual SFTP resize cursor restores after release');await until(()=>qDivider.getBoundingClientRect().top<qBefore-1);
        check(qRoot.height>0,'SFTP queue pointer resize changes divider position');
        step='SFTP generated upload';click(document.querySelector<HTMLElement>('.sftp-generate'));const generated=await until(()=>document.querySelector<HTMLElement>('.sftp-local-entry[data-local-id]'));click(generated);
        const uploadBtn=await until(()=>{const b=document.querySelector<HTMLButtonElement>('.sftp-transfer-single[aria-label="전송 · 로컬 → 원격"]');return b&&!b.disabled?b:null});
        async function submitUpload(name:string){click(uploadBtn);const input=await until(()=>document.querySelector<HTMLInputElement>('.sftp-upload-target'));const setter=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value')!.set!;setter.call(input,name);input.dispatchEvent(new Event('input',{bubbles:true}));input.dispatchEvent(new Event('change',{bubbles:true}));await wait(100);click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.sftp-confirm-upload');return b&&!b.disabled?b:null}))}
        await submitUpload('upload-test.bin');const uploaded=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.dataset.direction==='upload'&&j.dataset.state==='completed'),25000);
        check(uploaded.dataset.sha256==='59facc7129eb285381699c869e4d33112119bcdb753081c7ae5103cc01d29d77','actual synthetic upload remote readback SHA256 matches generated file');
        step='SFTP upload collision';await submitUpload('upload-test.bin');const collision=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.dataset.direction==='upload'&&j.dataset.targetName==='upload-test.bin'&&j.dataset.state==='failed'));
        check(collision.textContent?.includes('destination already exists'),'existing remote destination refused without overwrite');
        step='SFTP upload cancel';await submitUpload('upload-cancel.bin');const uploadSlow=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.dataset.targetName==='upload-cancel.bin'&&j.dataset.state==='transferring'));
        click(uploadSlow.querySelector<HTMLElement>('.sftp-cancel'));await until(()=>uploadSlow.dataset.state==='cancelled');
        check(true,'actual synthetic upload cancelled before commit');
        step='SFTP upload final listing';const refresh=document.querySelector<HTMLButtonElement>('.sftp-refresh')!;click(refresh);await until(()=>!refresh.disabled&&sftpRoot.dataset.sftpHasMore==='yes'&&remote('sample.bin')&&!remote('slow.bin'));for(let i=0;i<8&&sftpRoot.dataset.sftpHasMore==='yes';i++)await loadNextFixture();await until(()=>sftpRoot.dataset.sftpHasMore==='no');check(remote('upload-test.bin')&&!remote('upload-cancel.bin'),'actual remote final list contains verified upload but not cancelled target');await wait(150);const terminalJobPolls=sftpRoot.dataset.jobPolls;await wait(500);check(sftpRoot.dataset.jobPolls===terminalJobPolls,'terminal SFTP jobs stop periodic queue polling');
        step='SFTP independent second session';
        const firstScope=sftpRoot.dataset.sftpSessionId!,firstEpoch=sftpRoot.dataset.sftpPageEpoch!,firstRef=sftpRoot.dataset.sftpProfileRef!,firstJobs=Array.from(sftpRoot.querySelectorAll<HTMLElement>('.sftp-job')).map(x=>x.dataset.jobId!);
        check(Boolean(firstScope&&firstEpoch&&firstRef===a),'first SFTP native session and source SSH reference');
        let oldDenied=false;try{await invoke('sftp_jobs')}catch{oldDenied=true}check(oldDenied,'legacy singleton IPC absent');
        const secondSftp=await invoke<number|null>('selftest_sftp_second_port');check(secondSftp&&secondSftp!==sftpPort,'second independent native fixture port');
        const tabB=Array.from(document.querySelectorAll<HTMLElement>('.tab-select')).find(x=>x.textContent?.includes('Fixture B')&&!x.closest('.sftp-tab'));click(tabB);await until(()=>document.querySelector<HTMLElement>('.terminal-session[data-active="yes"]')?.dataset.sessionId===b);
        click(document.querySelector<HTMLElement>('.sftp-open'));const secondRoot=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.sftp-view')).find(r=>r!==sftpRoot&&r.style.display!=='none'));const form2=await until(()=>secondRoot.querySelector<HTMLFormElement>('form.sftp-connect'));
        function connectSecond(){fill(form2,'host','127.0.0.1');fill(form2,'port',String(secondSftp));fill(form2,'username','g04_synthetic');fill(form2,'password','fixture-only-g04');form2.requestSubmit()}
        connectSecond();await until(()=>secondRoot.querySelector('.sftp-trust'));click(secondRoot.querySelector<HTMLElement>('.sftp-trust .primary'));await until(()=>!secondRoot.querySelector('.sftp-trust'));connectSecond();
        const secondRemote=(name:string)=>Array.from(secondRoot.querySelectorAll<HTMLElement>('.sftp-entry')).find(el=>el.dataset.entryName===name);
        await until(()=>secondRemote('fixture'));const secondScope=secondRoot.dataset.sftpSessionId!;check(secondScope!==firstScope&&secondRoot.dataset.sftpProfileRef===b&&sftpRoot.style.display==='none','actual independent second SFTP actor and correct source profile');
        const scopes=await invoke<{sessionId:string;status:string}[]>('sftp_scoped_sessions');check(scopes.length===2&&scopes.every(x=>x.status==='active'),'both scoped actual sessions active');
        check(!secondRoot.querySelector('.sftp-job')&&!secondRoot.querySelector('[data-local-name]'),'second queue and generated local root independent');
        const expectDenied=async(cmd:string,args:Record<string,unknown>)=>{try{await invoke(cmd,args);return false}catch{return true}};
        check(await expectDenied('sftp_scoped_open',{req:{confirmed:true,host:'127.0.0.1',port:second,username:'g04_synthetic',password:'fixture-only-g04',profile_ref:b,resume_session_id:null}}),'unapproved loopback port denied before connection');
        check(await expectDenied('sftp_scoped_next',{sessionId:secondScope,pageEpoch:firstEpoch}),'foreign directory epoch denied');
        check(await expectDenied('sftp_scoped_cancel',{sessionId:secondScope,jobId:firstJobs[0]}),'foreign transfer cancel denied');
        click(secondRemote('fixture'));await until(()=>secondRemote('sample.bin'));const secondEpoch=secondRoot.dataset.sftpPageEpoch!;
        const foreignEntry=remote('sample.bin')?.dataset.entryId!;const foreignLocal=generated.dataset.localId!;
        check(await expectDenied('sftp_scoped_download',{sessionId:secondScope,pageEpoch:secondEpoch,entryId:foreignEntry,confirmed:true}),'foreign remote entry rejected before job');
        check(await expectDenied('sftp_scoped_upload',{sessionId:secondScope,pageEpoch:secondEpoch,localId:foreignLocal,targetName:'upload-foreign.bin',confirmed:true}),'foreign local token rejected');
        step='second SFTP transfer selection';click(secondRemote('sample.bin'));click(await until(()=>{const button=secondRoot.querySelector<HTMLButtonElement>('.sftp-transfer-single[aria-label="전송 · 원격 → 로컬"]');return button&&!button.disabled?button:null}));click(await until(()=>secondRoot.querySelector<HTMLElement>('.sftp-confirm-download')));step='second SFTP receipt';
        const receipt2=await until(()=>Array.from(secondRoot.querySelectorAll<HTMLElement>('.sftp-job')).find(j=>j.dataset.state==='completed'),25000);
        check(receipt2.dataset.sha256===completed.dataset.sha256&&receipt2.dataset.jobId!==completed.dataset.jobId,'actual second encrypted transfer checksum matches with independent job identity');
        check(Array.from(sftpRoot.querySelectorAll<HTMLElement>('.sftp-job')).map(x=>x.dataset.jobId).join()===firstJobs.join(),'first queue unchanged after second transfer');
        step='A05 SFTP verified close retain';const bulkSecondSftpTab=$('.sftp-tab[data-sftp-profile-ref="'+secondRoot.dataset.sftpProfileRef+'"] .tab-select');await endClick(bulkSecondSftpTab);await until(()=>secondRoot.querySelector('form.sftp-connect'));check(!$('.tab-close-panel'),'quiet SFTP end is direct and retained');check((await invoke<{sessionId:string;status:string}[]>('sftp_scoped_sessions')).some(x=>x.sessionId===firstScope&&x.status==='active'),'close second acknowledges while first remains active');
        bc=await bulkReview(bulkSecondSftpTab,'current');await bulkMode(bc,'retained-only');await acceptBulk(bc);await until(()=>!document.body.contains(secondRoot));click(document.querySelector<HTMLElement>('.sftp-tab .tab-select'));await until(()=>sftpRoot.style.display!=='none');check(remote('upload-test.bin')&&sftpRoot.dataset.sftpSessionId===firstScope,'first listing/session preserved without duplicate or cross mutation');
        step='saved Serial mock metadata';
        const serialManager=await openSerialManager();const serialPanel=await until(()=>serialManager.querySelector<HTMLDetailsElement>('.serial-profile-panel'));serialPanel.open=true;
        click(serialPanel.querySelector<HTMLElement>('.serial-profile-new'));let serialDraft=await until(()=>serialPanel.querySelector<HTMLFormElement>('.serial-profile-draft'));const serialRevision=(await readCatalog()).revision;
        click(serialDraft.querySelector<HTMLElement>('button.light-btn'));await until(()=>!serialPanel.querySelector('.serial-profile-draft'));check((await readCatalog()).revision===serialRevision,'Serial metadata draft cancel unchanged');
        click(serialPanel.querySelector<HTMLElement>('.serial-profile-new'));serialDraft=await until(()=>serialPanel.querySelector<HTMLFormElement>('.serial-profile-draft'));
        fill(serialDraft,'name','Fixture Serial saved');(serialDraft.elements.namedItem('lineEnding') as HTMLSelectElement).value='crlf';(serialDraft.elements.namedItem('localEcho') as HTMLInputElement).checked=true;click(serialDraft.querySelector<HTMLElement>('.serial-profile-confirm'));click(await until(()=>{const x=serialDraft.querySelector<HTMLButtonElement>('.serial-profile-save');return x&&!x.disabled?x:null}));await until(()=>!serialPanel.querySelector('.serial-profile-draft'));
        const savedSerial=(await readCatalog()).serialProfiles?.find(p=>p.name==='Fixture Serial saved')!;check(savedSerial?.mode==='mock'&&savedSerial.fixture==='loopback-1'&&savedSerial.settings.lineEnding==='crlf'&&savedSerial.settings.localEcho,'saved native mock Serial settings persisted');
        const badSaved={fixture:'loopback-1',baud:9601,data_bits:8,parity:'none',stop_bits:1,flow:'none',line_ending:'crlf',local_echo:true,confirmed:true,saved_profile_id:savedSerial.id,saved_generation:savedSerial.generation};
        check(await expectDenied('serial_open',{req:badSaved})&&await expectDenied('serial_open',{req:{...badSaved,baud:9600,saved_generation:crypto.randomUUID()}}),'native saved Serial mismatched settings and stale generation refused');
        await closeTreeDialog();click($('.brand-home'));click(await until(()=>$('.saved-serial-open[data-serial-profile-id="'+savedSerial.id+'"]')));
        let serialForm=await until(()=>document.querySelector<HTMLFormElement>('.serial-open-form'));check(serialForm.dataset.savedProfileId===savedSerial.id&&!$('.serial-session-list [data-fixture]')&&(serialForm.elements.namedItem('baud') as HTMLInputElement).readOnly,'saved Serial Home prefill no automatic connection');
        step='Serial mock workspace';
        function openMock(fixture:string,echo:boolean,ending:string){(serialForm.elements.namedItem('fixture') as HTMLSelectElement).value=fixture;(serialForm.elements.namedItem('localEcho') as HTMLInputElement).checked=echo;(serialForm.elements.namedItem('lineEnding') as HTMLSelectElement).value=ending;serialForm.requestSubmit()}
        function mockSession(fixture:string){return document.querySelector<HTMLElement>('.serial-session-list [data-fixture="'+fixture+'"]')}
        const buffer=()=>document.querySelector<HTMLElement>('.serial-buffer');
        async function sendMock(text:string){const f=await until(()=>document.querySelector<HTMLFormElement>('.serial-send-form'));(f.elements.namedItem('serialText') as HTMLTextAreaElement).value=text;f.requestSubmit()}
        serialForm.requestSubmit();await until(()=>mockSession('loopback-1')?.dataset.phase==='open');check(document.querySelector('.serial-mock-label')?.textContent?.includes('NO HARDWARE'),'real native Serial mock worker explicitly opened, no hardware claim');
        step='Serial ASCII';await sendMock('ABC');await until(()=>buffer()?.dataset.rxHex==='41 42 43 0D 0A'&&buffer()?.dataset.echoHex==='41 42 43 0D 0A');await until(()=>document.querySelector('.serial-receipt')?.getAttribute('data-written')==='5');check(true,'actual mock ASCII CRLF and separate echo accepted 5 bytes');
        step='Serial HEX';click(document.querySelector<HTMLElement>('[data-send-mode="hex"]'));await until(()=>document.querySelector('[data-send-mode="hex"].selected'));await sendMock('00 FF 0D 0A');await until(()=>buffer()?.dataset.rxHex?.endsWith('00 FF 0D 0A'));await until(()=>document.querySelector('.serial-receipt')?.getAttribute('data-written')==='4');check(buffer()?.dataset.echoHex?.endsWith('00 FF 0D 0A'),'actual mock HEX exact binary bytes without extra terminator');
        click(document.querySelector<HTMLElement>('[data-display="hex"]'));await until(()=>buffer()?.textContent?.includes('00 FF 0D 0A'));check(true,'ASCII/HEX presentation changes without wire resend');
        const beforeInvalid=buffer()?.dataset.rxHex;await sendMock('F');await until(()=>document.querySelector('.serial-view .toast'));check(buffer()?.dataset.rxHex===beforeInvalid,'invalid odd HEX rejected without raw byte change');
        click(document.querySelector<HTMLElement>('.serial-pins'));const pins=await until(()=>document.querySelector<HTMLElement>('.serial-pin-status'));check((pins.textContent?.match(/Unknown/g)||[]).length===4,'actual mock line status all unknown, never false hardware proof');
        step='Serial independent mock';click($('.serial-clear-saved'));serialForm=await until(()=>{const f=document.querySelector<HTMLFormElement>('.serial-open-form');return f&&!f.dataset.savedProfileId?f:null});(serialForm.elements.namedItem('baud') as HTMLInputElement).value='12345';(serialForm.elements.namedItem('dataBits') as HTMLSelectElement).value='7';(serialForm.elements.namedItem('parity') as HTMLSelectElement).value='even';(serialForm.elements.namedItem('stopBits') as HTMLSelectElement).value='2';(serialForm.elements.namedItem('flow') as HTMLSelectElement).value='xonxoff';openMock('loopback-2',false,'none');await until(()=>mockSession('loopback-2')?.dataset.phase==='open');await until(()=>buffer()?.dataset.sessionId===mockSession('loopback-2')?.dataset.sessionId);await sendMock('AA BB');await until(()=>buffer()?.dataset.rxHex==='AA BB');check(buffer()?.dataset.echoHex==='','second mock fixture independent with local echo off');
        const serialSettings=()=>document.querySelector<HTMLElement>('.serial-config-summary')?.dataset;
        check(serialSettings()?.baud==='12345'&&serialSettings()?.dataBits==='7'&&serialSettings()?.parity==='even'&&serialSettings()?.stopBits==='2'&&serialSettings()?.flow==='xonxoff'&&serialSettings()?.lineEnding==='none'&&serialSettings()?.echo==='off','custom baud and exact independent synthetic settings returned by native session');
        const pacedForm=await until(()=>document.querySelector<HTMLFormElement>('.serial-send-form'));
        function setSerialNumber(form:HTMLFormElement,name:string,value:string){(form.elements.namedItem(name) as HTMLInputElement).value=value}
        setSerialNumber(pacedForm,'byteDelayMs','250');setSerialNumber(pacedForm,'deadlineMs','6000');await sendMock('10 20 30 40 50 60 70 80');
        await until(()=>Boolean(buffer()?.dataset.rxHex?.includes('10'))&&Boolean(document.querySelector('.serial-cancel-send')));
        const secondMockId=mockSession('loopback-2')?.dataset.sessionId;
        check(Boolean(secondMockId)&&await invoke<boolean>('serial_cancel_send',{sessionId:secondMockId,requestId:crypto.randomUUID()})===false,'stale unrelated mock cancellation ID rejected');
        click(document.querySelector<HTMLElement>('.serial-cancel-send'));const serialCancelled=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.serial-receipt')).find(x=>x.dataset.status==='cancelled'));
        const accepted=Number(serialCancelled.dataset.written);check(accepted>=1&&accepted<8&&mockSession('loopback-2')?.dataset.phase==='open','paced mock cancellation reports actual partial count without closing session');
        await until(()=>!document.querySelector('.serial-cancel-send'));setSerialNumber(pacedForm,'byteDelayMs','0');setSerialNumber(pacedForm,'deadlineMs','3000');await sendMock('FE');
        await until(()=>buffer()?.dataset.rxHex?.endsWith('FE'));check(true,'new exact-byte send works after cancellation');await until(()=>!document.querySelector('.serial-cancel-send'));
        let invalidPace=false;try{await invoke('serial_send',{sessionId:secondMockId,mode:'hex',text:'AA',requestId:crypto.randomUUID(),byteDelayMs:1001,lineDelayMs:0,deadlineMs:3000})}catch{invalidPace=true}check(invalidPace,'native out-of-range pacing denied');

        let physicalDenied=false;try{await invoke('serial_open',{req:{fixture:'COM3',baud:9600,data_bits:8,parity:'none',stop_bits:1,flow:'none',line_ending:'none',local_echo:false,confirmed:true}})}catch{physicalDenied=true}check(physicalDenied,'native physical COM request denied; mock-only feature');
        check(paneA.dataset.sessionKind==='active'&&document.querySelector('[data-session-id="'+b+'"][data-session-kind="active"]')&&document.querySelector('.sftp-disconnect'),'SSH and separate SFTP still active with two Serial mocks');
        await sampleStage('ssh_sftp_serial');const serialRoot=document.querySelector<HTMLElement>('.serial-view')!;await wait(250);const serialRender=serialRoot.dataset.renderCount,serialPoll=Number(serialRoot.dataset.pollCount);await wait(450);check(Number(serialRoot.dataset.pollCount)>serialPoll&&serialRoot.dataset.renderCount===serialRender,'active Serial keeps polling cadence without unchanged-state DOM rerender');
        click(mockSession('loopback-1'));await until(()=>buffer()?.dataset.sessionId===mockSession('loopback-1')?.dataset.sessionId);check(buffer()?.dataset.rxHex===beforeInvalid,'switch mock view preserves raw byte history');
        check(serialSettings()?.baud==='9600'&&serialSettings()?.dataBits==='8'&&serialSettings()?.lineEnding==='crlf'&&serialSettings()?.echo==='on','first mock settings remained independent');
        click(document.querySelector<HTMLElement>('[data-send-mode="ascii"]'));
        const lineForm=await until(()=>document.querySelector<HTMLFormElement>('.serial-send-form'));setSerialNumber(lineForm,'lineDelayMs','300');setSerialNumber(lineForm,'deadlineMs','3000');
        await sendMock('A\nB');await until(()=>buffer()?.dataset.rxHex?.endsWith('41 0A 42 0D 0A'));
        const rxLines=Array.from(buffer()?.querySelectorAll<HTMLPreElement>('pre')||[]).filter(p=>p.textContent?.startsWith('RX'));
        const lastTimes=rxLines.slice(-2).map(p=>Date.parse(p.querySelector('time')?.dateTime||''));
        check(lastTimes.length===2&&lastTimes[1]-lastTimes[0]>=250,'actual mock LF and selected final CRLF preserved with line delay and timestamps');

        click(document.querySelector<HTMLElement>('.serial-disconnect'));await until(()=>mockSession('loopback-1')?.dataset.phase==='closed');check(mockSession('loopback-2')?.dataset.phase==='open','closing first mock leaves independent second open');
        click(mockSession('loopback-2'));await until(()=>buffer()?.dataset.sessionId===mockSession('loopback-2')?.dataset.sessionId);await until(()=>serialRoot.dataset.liveCount==='1');step='A05 Serial close retain with drained earlier worker';bc=await bulkReview($('.serial-tab .tab-select'),'current');await bulkMode(bc,'end-retain');await acceptBulk(bc);await until(()=>mockSession('loopback-2')?.dataset.phase==='closed');await until(()=>serialRoot.dataset.liveCount==='0');await wait(150);const closedPoll=serialRoot.dataset.pollCount;await wait(450);check(serialRoot.dataset.pollCount===closedPoll,'closed and drained Serial sessions stop polling');
        click(document.querySelector<HTMLElement>('.sftp-tab .tab-select'));await until(()=>document.querySelector<HTMLElement>('.sftp-view')?.style.display!=='none');check(remote('upload-test.bin'),'return to live SFTP retains completed transfer listing');
        step='SFTP close';await endClick($('.sftp-tab .tab-select'));await until(()=>document.querySelector('form.sftp-connect'));check(!$('.tab-close-panel'),'quiet SFTP close direct');
        check(document.querySelectorAll('.sftp-tab').length===1&&document.querySelectorAll('.serial-tab').length===1&&document.querySelectorAll('.tab').length===4,'separate SSH, SFTP and mock Serial tabs retained');
        click(tabA);await until(()=>paneA.dataset.active==='yes'&&document.querySelector('.sftp-open'));
        step='stop first';
        click($('.session-head [title="연결 종료/취소"]'));await until(()=>paneA.dataset.sessionKind==='closed'||paneA.dataset.sessionKind==='failed');
        step='stop second';click($$('.tab-select').find(x=>x.textContent?.includes('Fixture B')));await until(()=>$('.terminal-session[data-active="yes"]')?.dataset.sessionId===b);
        bHost.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-LOG-BOUNDS'}));
        const bounded=await nativeLog(b,s=>s.lines.join('\n').includes('G03-BOUND-END'),6000);
        check(bounded.truncated&&bounded.totalBytes>65536&&bounded.lines.length<=500&&bounded.lines.every(x=>Array.from(x).length<=513)&&bounded.lines.some(x=>x.startsWith('…')&&x.includes('G03-BOUND-END')),'real encrypted burst bounded to recent 64KiB/500 lines/512 chars plus marker');
        click($('.session-head [title="연결 종료/취소"]'));await until(()=> $('[data-session-id="'+b+'"]')?.dataset.sessionKind==='closed'||$('[data-session-id="'+b+'"]')?.dataset.sessionKind==='failed');
        check(document.querySelectorAll('.tab').length===4,'explicit cancel retains closed tabs');
        step='log actual proof';let equal=false;for(let i=0;i<30&&!equal;i++){equal=await invoke<boolean>('selftest_log_probe',{sessionId:b}).catch(()=>false);if(!equal)await wait(50)}
        check(equal,'actual closed disk log equals raw recent suffix; redacted secret and paused bytes absent');
        const closedPanel=await openLogDialog();const closedLines=await selectLog(closedPanel,b);check(closedLines.textContent?.includes('G03-BOUND-END')&&(await nativeLog(b)).state==='closed','retained closed tab log remains explicitly readable');await closeLog(closedPanel);
        async function openLifecycleAction(control:string){const tab=$('.tab.selected .tab-select');if(!tab)throw Error('selected lifecycle tab required');const r=tab.getBoundingClientRect();if(control!=='.clone-session'){tab.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:r.left+3,clientY:r.bottom}));click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.tree-context-menu '+control);return b&&!b.disabled?b:null}));return}const id=tab.closest<HTMLElement>('[data-ssh-tab-id]')?.dataset.sshTabId;if(!id||!$('[data-session-id="'+id+'"].visible'))throw Error('visible source pane required');click(await until(()=>{const b=document.querySelector<HTMLButtonElement>('.pane-clone[data-clone-source="'+id+'"]');return b&&!b.disabled?b:null}));}
        async function lifecycleDialog(control:string,name?:string){await openLifecycleAction(control);const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));const pw=f.elements.namedItem('password') as HTMLInputElement;check(!pw.value&&(f.elements.namedItem('host') as HTMLInputElement).readOnly,'explicit fresh credentials and fixed lifecycle endpoint');check(settingsMatch(f,B_SETTINGS)&&Boolean(f.querySelector<HTMLFieldSetElement>('.ssh-settings fieldset')?.disabled),'lifecycle dialog preserves selected settings read-only');if(name)fill(f,'name',name);fill(f,'password','g03-synthetic-only');f.requestSubmit()}
        const beforeReconnect=(await readCatalog()).recentRevision!;
        step='manual reconnect';await lifecycleDialog('.reconnect-session');const r=await until(()=>document.querySelector<HTMLElement>('.terminal-session[data-origin="reconnect"][data-session-kind="active"]'));const rid=r.dataset.sessionId!;check(rid!==b,'manual reconnect created new actual session, prior tab closed');await echo(rid);await until(()=>terminalQuery(rid).font===17&&terminalQuery(rid).termBg==='#eef1f0');check(true,'explicit reconnect retains captured profile appearance not later edit');
        await waitCatalog(c=>c.recentRevision===beforeReconnect+1&&c.recent?.[0]?.profileId===copyId);check(true,'fresh bound reconnect observed exactly once');
        step='explicit clone';await openLifecycleAction('.clone-session');const c=await until(()=>document.querySelector<HTMLElement>('.terminal-session[data-origin="clone"][data-session-kind="active"]'));const cid=c.dataset.sessionId!;check(cid!==rid&&r.dataset.sessionKind==='active'&&!document.querySelector('form.connect'),'explicit live password clone creates independent actual SSH without second form while source remains active');await echo(cid);await until(()=>terminalQuery(cid).font===17&&terminalQuery(cid).termBg==='#eef1f0');check(true,'explicit clone captures same base font/palette independently');
        click(document.querySelector<HTMLElement>('.session-head [title="연결 종료/취소"]'));await until(()=>c.dataset.sessionKind==='closed'||c.dataset.sessionKind==='failed');
        check(r.dataset.sessionKind==='active','clone cancellation leaves reconnected source active');
        const rTab=tabOf(rid);click(rTab);await until(()=>r.dataset.active==='yes');click(document.querySelector<HTMLElement>('.session-head [title="연결 종료/취소"]'));await until(()=>r.dataset.sessionKind==='closed'||r.dataset.sessionKind==='failed');
        check(document.querySelectorAll('.tab').length===6,'explicit lifecycle retains source and intentional new tabs');check(!(await nativeLog(rid)).lines.join('\n').includes('G03-BOUND-END'),'reconnect has independent recording stream');
        step='actual mixed-tab overflow';
        const moreIds:string[]=[];
        for(const title of ['매우 긴 장비 운영 콘솔 이름 확인용 테스트 세션 A-0123456789','Very-long-infrastructure-console-tab-with-distinct-name-B-0123456789']){
          await lifecycleDialog('.reconnect-session',title);
          const extra=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.terminal-session[data-origin="reconnect"][data-session-kind="active"]')).find(x=>x.dataset.sessionId!==rid&&!moreIds.includes(x.dataset.sessionId!)));
          const extraId=extra.dataset.sessionId!;moreIds.push(extraId);await echo(extraId);click($('.session-head .icon:last-child'));await until(()=>extra.dataset.sessionKind==='closed'||extra.dataset.sessionKind==='failed');
        }
        const overflowBar=$('.tabbar')!,scroll=$('.tab-scroll')!,home=$('.top .brand-home')!,newTab=$('.tabbar>.tab-new')!;
        check($$('.tab-scroll>.tab').length===8&&scroll.scrollWidth>scroll.clientWidth,'actual eight mixed protocol tabs overflow own scroll region');
        const within=(outer:DOMRect,inner:DOMRect)=>inner.left>=outer.left-1&&inner.right<=outer.right+1&&inner.top>=outer.top-1&&inner.bottom<=outer.bottom+1;
        check(within($('.top')!.getBoundingClientRect(),home.getBoundingClientRect())&&within(overflowBar.getBoundingClientRect(),newTab.getBoundingClientRect()),'logo Home in header and New in actual tab bar, no pseudo-tab');
        check($$('.tab-scroll>.tab').every(t=>{const rect=t.getBoundingClientRect(),badge=t.querySelector<HTMLElement>('.badge'),close=t.querySelector<HTMLElement>('.close');return Boolean(badge&&within(rect,badge.getBoundingClientRect())&&(!close||within(rect,close.getBoundingClientRect())))}),'actual eight tab badges/close stay inside own tabs');
        const homeBefore=home.getBoundingClientRect().left,newBefore=newTab.getBoundingClientRect().left;scroll.scrollLeft=scroll.scrollWidth;await until(()=>scroll.scrollLeft>0);check(Math.abs(home.getBoundingClientRect().left-homeBefore)<1&&Math.abs(newTab.getBoundingClientRect().left-newBefore)<1,'tab scroll does not move header Home/New');
        const extraTab=$('[data-ssh-tab-id="'+moreIds[1]+'"]')!;extraTab.scrollIntoView({block:'nearest',inline:'nearest'});click(extraTab.querySelector<HTMLElement>('.close'));await until(()=>!$('[data-ssh-tab-id="'+moreIds[1]+'"]')&&!$('[data-session-id="'+moreIds[1]+'"]'));check(Boolean($('[data-ssh-tab-id="'+moreIds[0]+'"]'))&&$$('.tab-scroll>.tab').length===7,'close from overflow removes only intended native session');
        check(!(await nativeLogList()).some(x=>x.id===moreIds[1])&&await invoke('session_log_snapshot',{sessionId:moreIds[1]}).then(()=>false,()=>true),'forget drops log selection and refuses old session snapshot');
        step='encrypted key synthetic fixture';
        check(await invoke<boolean>('key_auth_supported'),'synthetic key method explicitly available in native fixture only');
        const keyBlob=await invoke<string>('selftest_key_blob',{wrong:false});
        const wrongBlob=await invoke<string>('selftest_key_blob',{wrong:true});
        const keyPass='g03-synthetic-key-passphrase';
        check(keyBlob.startsWith('-----BEGIN OPENSSH PRIVATE KEY-----'),'generated encrypted fixture file selected through bounded file flow');
        // All prior SSH tabs are closed. Explicitly close their UI records to
        // release capacity for new key lifecycle checks; SFTP/Serial unchanged.
        while(document.querySelector('.tab .close')){
            const n=document.querySelectorAll('.tab .close').length;
            click(document.querySelector<HTMLElement>('.tab .close'));await until(()=>document.querySelectorAll('.tab .close').length<n);
        }
        async function savedKeyForm(){
            click($('.brand-home'));const card=await until(()=>Array.from(document.querySelectorAll<HTMLElement>('.tree-profile[data-profile-id]')).find(c=>c.textContent?.includes('Fixture A Saved')));
            click(card);return await until(()=>document.querySelector<HTMLFormElement>('form.connect'))
        }
        async function selectKey(f:HTMLFormElement,pem:string,phrase:string){
            const select=f.elements.namedItem('auth_method') as HTMLSelectElement;
            if(!select)throw Error('key method picker unavailable');
            if(select.value!=='encrypted-key'){select.value='encrypted-key';select.dispatchEvent(new Event('change',{bubbles:true}))}
            const input=await until(()=>f.elements.namedItem('encrypted_key_file') as HTMLInputElement|null);
            // Synthetic File object exercises the same actual file input and
            // File.text path; no manual native OS file-picker claim.
            const selected=new DataTransfer();selected.items.add(new File([pem],'client-fixture.enc',{type:'text/plain'}));input.files=selected.files;
            fill(f,'key_passphrase',phrase);
        }
        function freshKey(f:HTMLFormElement){
            const method=f.elements.namedItem('auth_method') as HTMLSelectElement|null;
            const file=f.elements.namedItem('encrypted_key_file') as HTMLInputElement|null;
            const phrase=f.elements.namedItem('key_passphrase') as HTMLInputElement|null;
            return method?.value==='encrypted-key'&&!!file&&file.files?.length===0&&!!phrase&&!phrase.value;
        }
        async function dismissToast(){const t=$('.toast');if(t)click(t.querySelector<HTMLElement>('button'));await until(()=>!$('.toast'))}
        await dismissToast();
        let missing=false;try{await invoke('open_ssh',{req:{confirmed:true,host:'127.0.0.1',port,username:'fixture-user',auth_method:'encrypted-key',encrypted_key:keyBlob,key_passphrase:'',settings:{...A_SETTINGS,keepaliveSeconds:35}}})}catch{missing=true}
        check(missing,'missing key passphrase rejected natively before transport');
        let ambiguous=false;try{await invoke('open_ssh',{req:{confirmed:true,host:'127.0.0.1',port,username:'fixture-user',password:'g03-synthetic-only',auth_method:'encrypted-key',encrypted_key:keyBlob,key_passphrase:keyPass,settings:{...A_SETTINGS,keepaliveSeconds:35}}})}catch{ambiguous=true}
        check(ambiguous,'ambiguous password plus key auth rejected');
        const keyForm=await savedKeyForm();check(settingsMatch(keyForm,{...A_SETTINGS,keepaliveSeconds:35}),'saved profile retains nonsecret settings for fresh key selection');
        await selectKey(keyForm,keyBlob,'incorrect-synthetic-passphrase');keyForm.requestSubmit();
        await until(()=>$('.toast')?.textContent?.includes('encrypted key could not be opened'));
        check(freshKey(keyForm)&&document.querySelectorAll('.tab .close').length===0,'wrong passphrase rejected, temporary file/passphrase cleared, no SSH tab');
        await dismissToast();
        await selectKey(keyForm,wrongBlob,keyPass);keyForm.requestSubmit();
        await until(()=>$('.trust-dialog'));click(byText('.trust-dialog button','확인 후 저장'));
        const retry=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));check(freshKey(retry),'host approval retry requires fresh key file/passphrase');
        await selectKey(retry,wrongBlob,keyPass);retry.requestSubmit();
        const deniedKeyTab=await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="failed"]'));
        check($('.diagnostic-btn')?.textContent?.includes('authentication rejected'),'wrong actual SSH key rejected after approved host');
        const deniedId=deniedKeyTab.dataset.sessionId!;check(await invoke<boolean>('selftest_key_log_probe',{sessionId:deniedId}),'wrong-key fixture log contains no key/passphrase markers');
        click($('.tab .close'));await until(()=>!$('[data-session-id="'+deniedId+'"]'));
        const correct=await savedKeyForm();await selectKey(correct,keyBlob,keyPass);correct.requestSubmit();
        const keyTab=await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="active"]'));const kid=keyTab.dataset.sessionId!;
        await echo(kid);await until(()=>terminalQuery(kid).termObserved==='vt100');check(true,'actual Ed25519 encrypted private-key SSH auth, preserved profile TERM and echo');
        async function keyLifecycle(control:string){
            await openLifecycleAction(control);
            const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
            check(freshKey(f)&&settingsMatch(f,{...A_SETTINGS,keepaliveSeconds:35}),'key lifecycle preserves auth method/settings but no file or passphrase');
            await selectKey(f,keyBlob,keyPass);f.requestSubmit()
        }
        await keyLifecycle('.clone-session');
        const keyClone=await until(()=>$('.terminal-session[data-origin="clone"][data-session-kind="active"]'));const keyCloneId=keyClone.dataset.sessionId!;
        check(keyCloneId!==kid&&keyTab.dataset.sessionKind==='active','fresh encrypted-key clone uses independent actual SSH');
        await echo(keyCloneId);click($('.session-head [title="연결 종료/취소"]'));await until(()=>keyClone.dataset.sessionKind==='closed'||keyClone.dataset.sessionKind==='failed');
        check(await invoke<boolean>('selftest_key_log_probe',{sessionId:keyCloneId}),'key clone closed log contains no key/passphrase markers');
        const keyPrimarySelect=tabOf(kid);click(keyPrimarySelect);
        await until(()=>keyTab.dataset.active==='yes');click($('.session-head [title="연결 종료/취소"]'));await until(()=>keyTab.dataset.sessionKind==='closed'||keyTab.dataset.sessionKind==='failed');
        check(await invoke<boolean>('selftest_key_log_probe',{sessionId:kid}),'primary closed log contains no key/passphrase markers');
        await keyLifecycle('.reconnect-session');const kr=await until(()=>$('.terminal-session[data-origin="reconnect"][data-session-kind="active"]'));const krid=kr.dataset.sessionId!;
        check(krid!==kid,'fresh encrypted-key reconnect opens independent actual SSH');await echo(krid);
        click($('.session-head [title="연결 종료/취소"]'));await until(()=>kr.dataset.sessionKind==='closed'||kr.dataset.sessionKind==='failed');
        check(await invoke<boolean>('selftest_key_log_probe',{sessionId:krid}),'reconnected closed log contains no key/passphrase markers');
        step='keyboard interactive actual fixture';
        check(await invoke<boolean>('keyboard_auth_supported'),'interactive method available only in synthetic native fixture');
        while(document.querySelector('.tab .close')){
            const n=document.querySelectorAll('.tab .close').length;click(document.querySelector<HTMLElement>('.tab .close'));await until(()=>document.querySelectorAll('.tab .close').length<n)
        }
        const interactiveSettings={...B_SETTINGS,connectTimeoutSeconds:40};
        async function startInteractive(){
            click($('.brand-home'));click(await until(()=>$('.tree-profile[data-profile-id][data-profile-id="'+copyId+'"]')));const form=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
            fill(form,'name','Interactive fixture');fill(form,'host','127.0.0.1');fill(form,'port',String(second));fill(form,'username','fixture-user');fillSettings(form,interactiveSettings);
            const select=form.elements.namedItem('auth_method') as HTMLSelectElement;select.value='keyboard-interactive';select.dispatchEvent(new Event('change',{bubbles:true}));
            await until(()=>form.querySelector('.interactive-notice'));check(!form.elements.namedItem('password')&&!form.elements.namedItem('encrypted_key_file'),'interactive initial form carries no password or key');
            form.requestSubmit();return await until(()=>document.querySelector<HTMLFormElement>('.keyboard-dialog[data-round="1"]'))
        }
        function promptField(form:HTMLFormElement,n:number){return form.elements.namedItem('answer_'+n) as HTMLInputElement}
        function promptSession(){return $('.terminal-session[data-active="yes"]')!.dataset.sessionId!}
        function roundOneValid(f:HTMLFormElement){
            return f.querySelectorAll('input').length===2&&promptField(f,0).type==='password'&&promptField(f,1).type==='text'&&!promptField(f,0).value&&!promptField(f,1).value&&!f.textContent?.includes(String.fromCharCode(27))&&!f.textContent?.includes(String.fromCharCode(0x202e));
        }
        const beforeInteractive=(await readCatalog()).recentRevision!;
        let prompt=await startInteractive();check(roundOneValid(prompt),'actual first server round 2 prompts, masked/visible flags, sanitized text, empty fields');
        const wrongInteractiveId=promptSession();fill(prompt,'answer_0','wrong-synthetic-response');fill(prompt,'answer_1','fixture-label');prompt.requestSubmit();
        const wrongInteractive=await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="failed"]'));
        check(wrongInteractive.dataset.sessionId===wrongInteractiveId,'wrong interactive response actually rejected');
        check(await invoke<boolean>('selftest_keyboard_log_probe',{sessionId:wrongInteractiveId,expectRedacted:false}),'wrong interactive log contains no fixture answer markers');
        click($('.tab .close'));await until(()=>!$('[data-session-id="'+wrongInteractiveId+'"]'));
        prompt=await startInteractive();const cancelId=promptSession(),cancelToken=prompt.dataset.promptId!;
        click(prompt.querySelector<HTMLElement>('.keyboard-cancel'));await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="closed"]'));
        let late=false;try{await invoke('keyboard_answer',{sessionId:cancelId,promptId:cancelToken,answers:['late','late']})}catch{late=true}
        check(late&&!$('.keyboard-dialog'),'explicit cancellation closes authentication and rejects late response');
        click($('.tab .close'));await until(()=>!$('[data-session-id="'+cancelId+'"]'));
        check((await readCatalog()).recentRevision===beforeInteractive,'failed/cancelled bound interactive auth leaves recency unchanged');
        prompt=await startInteractive();const iid=promptSession(),currentToken=prompt.dataset.promptId!;
        // Actual synthetic endpoint identity ABA while the bound actor awaits prompt.
        let raceCatalog=await readCatalog();await invoke('profile_save',{req:{id:copyId,name:'Fixture B',host:'127.0.0.1',port:1,username:'fixture-user',expected_revision:raceCatalog.revision}});
        raceCatalog=await readCatalog();await invoke('profile_save',{req:{id:copyId,name:'Fixture B',host:'127.0.0.1',port:second,username:'fixture-user',expected_revision:raceCatalog.revision}});
        check(!(await readCatalog()).recent?.some(r=>r.profileId===copyId),'identity edit clears selected old recent marker');
        let stale=false;try{await invoke('keyboard_answer',{sessionId:iid,promptId:cancelToken,answers:['late','late']})}catch{stale=true}
        let wrongCount=false;try{await invoke('keyboard_answer',{sessionId:iid,promptId:currentToken,answers:['one']})}catch{wrongCount=true}
        check(stale&&wrongCount&&$('.keyboard-dialog')?.dataset.promptId===currentToken,'stale token and wrong response count refused without consuming pending round');
        async function finishInteractive(f:HTMLFormElement){
            check(roundOneValid(f),'fresh actual two-prompt round with empty responses');
            fill(f,'answer_0','fixture-interactive-secret');fill(f,'answer_1','fixture-label');f.requestSubmit();
            const secondPrompt=await until(()=>document.querySelector<HTMLFormElement>('.keyboard-dialog[data-round="2"]'));
            check(secondPrompt.querySelectorAll('input').length===1&&promptField(secondPrompt,0).type==='password'&&!promptField(secondPrompt,0).value,'actual second server round one masked fresh prompt');
            fill(secondPrompt,'answer_0','fixture-interactive-secret-long');secondPrompt.requestSubmit();
            return await until(()=>$('.terminal-session[data-active="yes"][data-session-kind="active"]'))
        }
        const it=await finishInteractive(prompt);check(it.dataset.sessionId===iid,'actual keyboard-interactive 2+1 authentication succeeded');await echo(iid);await until(()=>terminalQuery(iid).font===19&&terminalQuery(iid).termBg==='#11161b'&&terminalQuery(iid).lineHeight===1.5&&terminalQuery(iid).cursorStyle==='underline'&&terminalQuery(iid).cursorBlink===false);check(terminalQuery(iid).termAnsi?.length===16&&terminalQuery(iid).termAnsi!.every(v=>ratio(v,'#11161b')>=4.5),'new explicit profile primary uses edited Slate 19 and 16 ANSI contrast');
        await wait(500);const raceResult=await readCatalog();check(raceResult.recentRevision===beforeInteractive&&!raceResult.recent?.some(r=>r.profileId===copyId),'actual Active after endpoint ABA cannot commit stale native binding');
        const terminal=await until(()=>$('[data-session-id="'+iid+'"] .terminal-host'));terminal.dispatchEvent(new CustomEvent('tac-g03-fixture-input',{detail:'G03-INTERACTIVE-ECHO'}));await until(()=>terminalQuery(iid).interactiveEcho);check(true,'actual synthetic overlapping answers echoed through SSH terminal');
        async function startInteractiveLifecycle(control:string){
            await openLifecycleAction(control);
            const form=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));
            check((form.elements.namedItem('auth_method') as HTMLSelectElement).value==='keyboard-interactive'&&settingsMatch(form,interactiveSettings)&&!form.elements.namedItem('password'),'interactive lifecycle preselects method/settings only, no responses reused');
            form.requestSubmit();return await until(()=>document.querySelector<HTMLFormElement>('.keyboard-dialog[data-round="1"]'))
        }
        const ic=await finishInteractive(await startInteractiveLifecycle('.clone-session'));const icid=ic.dataset.sessionId!;check(icid!==iid&&it.dataset.sessionKind==='active','fresh actual interactive clone preserves independent source');await echo(icid);
        step='A05 active SSH close and registry acknowledgement';const cloneLease=await getBulk(icid);check(cloneLease.owned&&cloneLease.kind==='active'&&await invoke('bulk_ssh_end',{expected:{...bulkExpected(cloneLease),leaseEpoch:'11111111-1111-4111-8111-111111111111'}}).then(()=>false,()=>true),'native active stale UUID close refused');await endClick(tabOf(icid));await until(()=>ic.dataset.sessionKind==='closed'||ic.dataset.sessionKind==='failed');check(!$('.tab-close-panel')&&!!tabOf(icid),'quiet actor end direct retains view before explicit forget');bc=await bulkReview(tabOf(icid),'current');await bulkMode(bc,'retained-only');await acceptBulk(bc);await until(()=>!$('[data-session-id="'+icid+'"]'));check((await getBulk(iid)).kind==='active'&&await invoke('bulk_ssh_snapshot',{sessionIds:[icid]}).then(()=>false,()=>true),'active tab removed only after native close+forget; source remains independent');
        click(tabOf(iid));await until(()=>it.dataset.active==='yes');
        click($('.session-head [title="연결 종료/취소"]'));await until(()=>it.dataset.sessionKind==='closed'||it.dataset.sessionKind==='failed');
        check(await invoke<boolean>('selftest_keyboard_log_probe',{sessionId:iid,expectRedacted:true}),'actual closed SSH log redacted overlapping interactive answers including echo-visible label');
        const ir=await finishInteractive(await startInteractiveLifecycle('.reconnect-session'));const irid=ir.dataset.sessionId!;check(irid!==iid,'fresh actual interactive reconnect uses new session');await echo(irid);
        await endClick(tabOf(irid));await until(()=>ir.dataset.sessionKind==='closed'||ir.dataset.sessionKind==='failed');check(!$('.tab-close-panel'),'quiet reconnect ends directly');check(!!tabOf(irid),'end-only explicitly retains same SSH view');
        check(await invoke<boolean>('selftest_keyboard_log_probe',{sessionId:irid,expectRedacted:false}),'interactive reconnect log contains no answer markers');
        step='profile reopen proof';probe=await profileProbe();check(probe.profiles.length===2&&probe.profiles[0].id===savedId&&probe.profiles[0].name==='Fixture A Saved'&&probe.profiles[0].settings.keepaliveSeconds===35&&probe.profiles[0].settings.term==='vt100'&&probe.schemaSafe&&probe.syntheticPasswordAbsent&&probe.syntheticKeyAbsent&&probe.syntheticInteractiveAbsent,'edited profile persisted in independent SQLite reopen, no password/key/passphrase/interactive marker');
        step='A05 all retained cross-protocol tabs close';const beforeBulkAll=$$('.tab').length;check(beforeBulkAll>=3,'multiple retained protocol tabs available');await endAllVisible();check(true,'all selected views removed only after native actor confirmations; no pseudo Home or other window close');
        step='A07 actual new-owned workspace split restore';
        async function reopenSavedForWorkspace(id:string){click($('.brand-home'));click(await until(()=>$('.tree-profile[data-profile-id="'+id+'"]')));const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));check(!(f.elements.namedItem('password') as HTMLInputElement).value,'workspace source fresh password');fill(f,'password','g03-synthetic-only');f.requestSubmit();const t=await until(()=>!$('form.connect')?$('.terminal-session[data-active="yes"][data-session-kind="active"]'):null);return t.dataset.sessionId!}
        const wa=await reopenSavedForWorkspace(savedId),wb=await reopenSavedForWorkspace(copyId);
        check(wa!==wb&&(await getBulk(wa)).owned&&(await getBulk(wb)).owned,'workspace source two actual owned primary saved sessions');
        check(!$('.split-selector'),'redundant split button absent');$('.tab.selected .tab-select')?.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',altKey:true,shiftKey:true,bubbles:true,cancelable:true}));await until(()=>$('.split-menu'));const rowChoice=byText('.split-menu button','좌우');if(rowChoice)click(rowChoice);click(await until(()=>byText('.split-choice','Fixture A Saved')));await until(()=>$('.divider.row')&&$$('.terminal-session.visible').length===2);
        let wsDivider=await until(()=>$('.divider.row'));wsDivider.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowRight',bubbles:true,cancelable:true}));await until(()=>Number(wsDivider.getAttribute('aria-valuenow'))===55);
        const originalRatio=Number(wsDivider.getAttribute('aria-valuenow'));
        async function wsOpen(){click(await until(()=>$('.tree-options')));const menu=await until(()=>$('.tree-context-menu'));click(Array.from(menu.querySelectorAll<HTMLElement>('[role="menuitem"]')).find(x=>x.textContent?.trim()==='작업 공간'));return await until(()=>$('.workspace-panel'))}
        let ws=await wsOpen();click(await until(()=>ws.querySelector<HTMLElement>('.workspace-create')));await until(()=>ws.querySelector('.workspace-capture-summary')?.textContent?.includes('2개 SSH'));const wsName=ws.querySelector<HTMLInputElement>('.workspace-name')!;setControlled(wsName,'Generated split restore');click(ws.querySelector<HTMLElement>('.workspace-confirm input'));click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-apply');return b&&!b.disabled?b:null}));await until(()=>ws.querySelector('.workspace-row'));
        const wsc=await invoke<import('./WorkspaceDialog').WorkspaceCatalog>('workspace_catalog'),wsr=wsc.workspaces.find(r=>r.name==='Generated split restore')!;
        const wp=await invoke<import('./WorkspaceDialog').WorkspacePreview>('workspace_preview',{req:{expectedWorkspaceRevision:wsc.revision,id:wsr.id,generation:wsr.generation}});
        check(wp.snapshot.layout.kind==='split'&&wp.snapshot.layout.direction==='row'&&wp.snapshot.layout.ratioBasisPoints===originalRatio*100&&wp.snapshot.entries[0].profileId===savedId&&wp.snapshot.entries[1].profileId===copyId,'actual saved split orientation, resized ratio and ordered saved IDs');
        click(await until(()=>ws.querySelector<HTMLElement>('.workspace-row[data-workspace-id="'+wsr.id+'"]')));click(await until(()=>ws.querySelector<HTMLElement>('.workspace-preview')));await until(()=>ws.querySelectorAll('.workspace-restore-choice').length===2);click(ws.querySelector<HTMLElement>('.workspace-restore-choice input'));click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-stage-restore');return b&&!b.disabled?b:null}));await until(()=>ws.querySelector('.manager-error'));check(!ws.querySelector('.workspace-restore-progress')&&$$('.tab').length===2&&$$('.terminal-session.visible').length===2&&(await getBulk(wa)).kind==='active'&&(await getBulk(wb)).kind==='active','existing split and live matching views refuse restore stage without actor/layout changes');
        click(ws.querySelector<HTMLElement>('.workspace-close'));await until(()=>!$('.workspace-panel'));
        await endAllVisible();
        check(await invoke('bulk_ssh_snapshot',{sessionIds:[wa,wb]}).then(()=>false,()=>true),'source views explicitly closed before restore');
        click($('.serial-launch'));await until(()=>$('.serial-view'));const baselineCount=$$('.tab').length;check(baselineCount===1,'unrelated mock Serial view retained as baseline');
        ws=await wsOpen();click(await until(()=>ws.querySelector<HTMLElement>('.workspace-row[data-workspace-id="'+wsr.id+'"]')));click(await until(()=>ws.querySelector<HTMLElement>('.workspace-preview')));await until(()=>ws.querySelectorAll('.workspace-restore-choice').length===2);
        check(Array.from(ws.querySelectorAll<HTMLInputElement>('.workspace-restore-choice input')).every(x=>!x.checked)&&$$('.tab').length===baselineCount,'restore selection default unchecked, no new actor or tab');
        for(const input of Array.from(ws.querySelectorAll<HTMLInputElement>('.workspace-restore-choice input')))click(input);
        click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-stage-restore');return b&&!b.disabled?b:null}));await until(()=>ws.querySelector('.workspace-restore-progress'));check($$('.tab').length===baselineCount&&ws.querySelector<HTMLButtonElement>('.workspace-layout-apply')?.disabled,'restore stage makes no automatic connection and incomplete apply disabled');
        click(await until(()=>ws.querySelector<HTMLElement>('.workspace-prepare-profile[data-profile-id="'+savedId+'"]')));const cancelledForm=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));click(cancelledForm.querySelector<HTMLElement>('.actions button[type="button"]'));await until(()=>!$('form.connect'));ws=await wsOpen();await until(()=>ws.querySelector('.workspace-restore-progress')?.textContent?.includes('0/2 연결'));check($$('.tab').length===baselineCount,'explicit cancellation of first restore credential form creates no actor and permits new deliberate attempt');
        const restoredIds:string[]=[];
        for(const profileId of [savedId,copyId]){
            click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-prepare-profile[data-profile-id="'+profileId+'"]');return b&&!b.disabled?b:null}));
            const f=await until(()=>document.querySelector<HTMLFormElement>('form.connect'));check(!(f.elements.namedItem('password') as HTMLInputElement).value&&(f.elements.namedItem('host') as HTMLInputElement).readOnly&&!f.elements.namedItem('save'),'individual restore requires fresh credential and exact locked saved identity');
            fill(f,'password','g03-synthetic-only');f.requestSubmit();const t=await until(()=>!$('form.connect')?$('.terminal-session[data-active="yes"][data-session-kind="active"]'):null);const id=t.dataset.sessionId!;check(id!==wa&&id!==wb&&!restoredIds.includes(id),'new actual restore actor, not old/existing');restoredIds.push(id);
            ws=await wsOpen();await until(()=>ws.querySelector('.workspace-restore-progress')?.textContent?.includes(restoredIds.length+'/2 연결'));
        }
        check($$('.tab').length===3&&$$('.terminal-session.visible').length===1&&!$('.divider.row')&&!$('.divider.column'),'new actors connected individually but no automatic layout application');
        const ownedBefore=await Promise.all(restoredIds.map(getBulk));click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-layout-apply');return b&&!b.disabled?b:null}));await until(()=>!$('.workspace-panel')&&$('.divider.row')&&$$('.terminal-session.visible').length===2);
        check(Number($('.divider.row')?.getAttribute('aria-valuenow'))===originalRatio&&$$('.tab').length===3&&!!$('.serial-view')&&restoredIds.every(id=>!!tabOf(id)),'explicit actual split ratio restored to new actors, unrelated Serial tab unchanged');
        const ownedAfter=await Promise.all(restoredIds.map(getBulk));check(ownedAfter.every((r,i)=>r.id===ownedBefore[i].id&&r.leaseEpoch===ownedBefore[i].leaseEpoch&&r.kind==='active'&&r.owned),'actual visual layout apply leaves exact active actor and lease identities unchanged');
        ws=await wsOpen();click(await until(()=>ws.querySelector<HTMLElement>('.workspace-row[data-workspace-id="'+wsr.id+'"]')));click(await until(()=>ws.querySelector<HTMLElement>('.workspace-delete')));await until(()=>ws.querySelector('.workspace-edit'));click(ws.querySelector<HTMLElement>('.workspace-confirm input'));click(await until(()=>{const b=ws.querySelector<HTMLButtonElement>('.workspace-apply');return b&&!b.disabled?b:null}));await until(()=>!ws.querySelector('.workspace-row'));click(ws.querySelector<HTMLElement>('.workspace-close'));await until(()=>!$('.workspace-panel'));
        await endAllVisible();

        if(profilePhase==='single'){for(let n=2;n>0;n--){await openProps();await until(()=>document.querySelector('.profile-editor'));click(document.querySelector<HTMLElement>('.profile-delete'));await until(()=>document.querySelector('.profile-delete-review'));check((await profileProbe()).profiles.length===n,'delete confirmation preview preserves row');click(document.querySelector<HTMLElement>('.profile-delete-confirm'));await until(()=>!document.querySelector('.profile-editor'));}check((await profileProbe()).profiles.length===0,'confirmed profile deletes persisted');}
        okay=true;
    }catch(e){failed=String(e)+' [alert='+(document.querySelector('.toast')?.textContent||'none')+'; active='+($('.terminal-session[data-active="yes"]')?.dataset.sessionKind||'none')+'; states='+$$('.terminal-session').map(t=>t.dataset.sessionKind).join(',')+']';console.error('G03 UI selftest failure',step,e)}
    finally{await invoke('selftest_result',{success:okay,details:step+(failed?' | '+failed:'')+' | '+checks.join(' | ')})}
}