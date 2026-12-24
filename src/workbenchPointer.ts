// UI-only gesture state. Native detach and resize operations remain in existing owners.
export const TAB_DRAG_THRESHOLD=5; // Approved v16 gesture threshold (CSS pixels).
export type Motion={pointerId:number;clientX:number;clientY:number};
export class TabMotion {
    private started=false;
    private readonly initial:Motion;
    constructor(initial:Motion){this.initial=initial}
    update(event:Motion):boolean{
        if(event.pointerId!==this.initial.pointerId)return false;
        if(Math.hypot(event.clientX-this.initial.clientX,event.clientY-this.initial.clientY)>=TAB_DRAG_THRESHOLD)this.started=true;
        return this.started;
    }
    get moved(){return this.started}
}
type CursorRole='grabbing'|'col-resize'|'row-resize';
let activeTab:{cancel:()=>void}|null=null;
let activeResize:{cancel:()=>void}|null=null;
function paint(doc:Document,role:CursorRole){doc.documentElement.dataset.tacCursor=role}
function erase(doc:Document,role:CursorRole){if(doc.documentElement.dataset.tacCursor===role)delete doc.documentElement.dataset.tacCursor}
function swallowSourceClick(source:HTMLElement){
    // Only suppress a captured tab's immediate synthetic pointer click. Never
    // swallow subsequent keyboard activation or unrelated buttons.
    const stop=(event:MouseEvent)=>{if(event.detail!==0){event.preventDefault();event.stopImmediatePropagation()}};
    source.addEventListener('click',stop,{capture:true,once:true});
    source.ownerDocument.defaultView?.setTimeout(()=>source.removeEventListener('click',stop,{capture:true}),0);
}
export function cancelTabPointer(){activeTab?.cancel()}
export function beginTabPointer(event:PointerEvent,source:HTMLElement,onDrop:(end:Motion)=>void,onStart?:()=>void,onMotion?:(point:Motion)=>void,onFinish?:()=>void){
    if(event.button!==0||(event.isTrusted&&event.isPrimary===false)||!source.isConnected)return;
    cancelTabPointer();activeResize?.cancel();
    const doc=source.ownerDocument,win=doc.defaultView,tracker=new TabMotion(event);
    const pointerId=event.pointerId;
    let alive=true;
    function cleanup(){
        if(!alive)return;alive=false;
        if(activeTab===gesture)activeTab=null;
        doc.removeEventListener('pointermove',move,{capture:true});doc.removeEventListener('pointerup',up,{capture:true});
        doc.removeEventListener('pointercancel',cancelPointer,{capture:true});doc.removeEventListener('keydown',key,{capture:true});
        doc.removeEventListener('visibilitychange',visibility,{capture:true});
        source.removeEventListener('lostpointercapture',lost,{capture:true});win?.removeEventListener('blur',cancel);
        erase(doc,'grabbing');onFinish?.();
        try{if(source.hasPointerCapture(pointerId))source.releasePointerCapture(pointerId)}catch{/* Already released. */}
    }
    function cancel(){if(tracker.moved)swallowSourceClick(source);cleanup()}
    function move(ev:PointerEvent){
        if(!alive||ev.pointerId!==pointerId)return;
        if(!source.isConnected){cancel();return}
        if(ev.isTrusted&&(ev.buttons&1)===0){cancel();return}
        const prior=tracker.moved;
        if(!tracker.update(ev))return;
        if(!prior)onStart?.();if(!prior&&ev.isTrusted){try{source.setPointerCapture(pointerId)}catch{/* Visual role remains in this document only. */}}
        paint(doc,'grabbing');onMotion?.(ev);ev.preventDefault();
    }
    function up(ev:PointerEvent){
        if(!alive||ev.pointerId!==pointerId)return;
        const prior=tracker.moved,moved=tracker.update(ev),connected=source.isConnected;if(moved&&!prior&&connected)onStart?.();
        if(moved){ev.preventDefault();swallowSourceClick(source)}
        cleanup();
        if(moved&&connected)onDrop(ev);
    }
    function cancelPointer(ev:PointerEvent){if(ev.pointerId===pointerId)cancel()}
    function lost(ev:PointerEvent){if(ev.pointerId===pointerId)cancel()}
    function key(ev:KeyboardEvent){if(ev.key==='Escape'){ev.preventDefault();cancel()}}
    function visibility(){if(doc.visibilityState==='hidden')cancel()}
    const gesture={cancel};activeTab=gesture;
    doc.addEventListener('pointermove',move,{capture:true,passive:false});
    doc.addEventListener('pointerup',up,{capture:true});doc.addEventListener('pointercancel',cancelPointer,{capture:true});
    doc.addEventListener('keydown',key,{capture:true});doc.addEventListener('visibilitychange',visibility,{capture:true});
    source.addEventListener('lostpointercapture',lost,{capture:true});win?.addEventListener('blur',cancel);
}
/** Visual tracking only for existing split and queue divider logic. No capture
 * or stopPropagation here, so the native application's handlers remain owners. */
export function installResizeCursor(doc:Document):()=>void{
    const win=doc.defaultView;
    function down(ev:PointerEvent){
        if(ev.button!==0||(ev.isTrusted&&ev.isPrimary===false)||!(ev.target instanceof Element))return;
        const el=ev.target.closest('.app .divider.row,.app .divider.column,.app .sftp-queue-divider');
        if(!el)return;
        cancelTabPointer();activeResize?.cancel();
        const role:CursorRole=el.matches('.divider.row')?'col-resize':'row-resize',id=ev.pointerId;
        let alive=true;
        function cancel(){
            if(!alive)return;alive=false;if(activeResize===gesture)activeResize=null;
            erase(doc,role);doc.removeEventListener('pointerup',end,{capture:true});
            doc.removeEventListener('pointercancel',end,{capture:true});doc.removeEventListener('lostpointercapture',end,{capture:true});
            doc.removeEventListener('visibilitychange',visibility,{capture:true});doc.removeEventListener('keydown',key,{capture:true});win?.removeEventListener('blur',cancel);
        }
        function end(e:PointerEvent){if(e.pointerId===id)cancel()}
        function key(e:KeyboardEvent){if(e.key==='Escape')cancel()}
        function visibility(){if(doc.visibilityState==='hidden')cancel()}
        const gesture={cancel};activeResize=gesture;paint(doc,role);
        doc.addEventListener('pointerup',end,{capture:true});doc.addEventListener('pointercancel',end,{capture:true});
        doc.addEventListener('lostpointercapture',end,{capture:true});doc.addEventListener('visibilitychange',visibility,{capture:true});
        doc.addEventListener('keydown',key,{capture:true});win?.addEventListener('blur',cancel);
    }
    doc.addEventListener('pointerdown',down,{capture:true});
    return ()=>{doc.removeEventListener('pointerdown',down,{capture:true});activeResize?.cancel();cancelTabPointer()};
}
