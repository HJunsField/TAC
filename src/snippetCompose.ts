// Pure Compose policy; no IPC, clipboard, network, terminal execution or DOM dispatch.
// UI/native integration must keep actual terminal ownership checks immediately before paste.
export type ComposeTarget={sessionId:string;epoch:number;state:string;owned:boolean;active:boolean;visible:boolean;queueBusy:boolean;reviewOpen:boolean};
export type ComposeDraft={sessionId:string;epoch:number;catalogRevision:number;snippetId:string;generation:string;text:string};
export type SnippetRead={revision:number;id:string;generation:string;body:string};
export type ComposeRequest={token:number;sessionId:string;selected:SnippetRead};
const LIMIT=4096,ENCODER=new TextEncoder();
export function validComposeText(text:string):boolean{
 if(typeof text!=='string'||!text.trim()||text.length>LIMIT||ENCODER.encode(text).length>LIMIT)return false;
 // First tranche: printable one-line insertion only; never Enter/TAB/ESC/control, bidi or zero-width.
 for(const char of text){const n=char.codePointAt(0)!;if(n<32||(n>=127&&n<=159)||(n>=0xd800&&n<=0xdfff)||(n>=0x200b&&n<=0x200f)||(n>=0x2028&&n<=0x202e)||(n>=0x2060&&n<=0x206f)||n===0xfeff)return false}
 return true
}
export function eligible(target:ComposeTarget):boolean{
 return typeof target.sessionId==='string'&&!!target.sessionId&&Number.isSafeInteger(target.epoch)&&target.epoch>=0&&target.state==='active'&&target.owned&&target.active&&target.visible&&!target.queueBusy&&!target.reviewOpen;
}
export function stageCompose(selected:SnippetRead,target:ComposeTarget):ComposeDraft|null{
 if(!eligible(target)||!Number.isSafeInteger(selected.revision)||selected.revision<0||!selected.id||!selected.generation||typeof selected.body!=='string'||ENCODER.encode(selected.body).length>LIMIT)return null;
 // Multiline saved snippets are shown for editing, but can never be committed until one valid line.
 return {sessionId:target.sessionId,epoch:target.epoch,catalogRevision:selected.revision,snippetId:selected.id,generation:selected.generation,text:selected.body}
}
export function canCommitCompose(draft:ComposeDraft,current:ComposeTarget,latestRevision:number,edited:string,confirmed:boolean):boolean{
 return confirmed===true&&eligible(current)&&draft.sessionId===current.sessionId&&draft.epoch===current.epoch&&draft.catalogRevision===latestRevision&&validComposeText(edited);
}
