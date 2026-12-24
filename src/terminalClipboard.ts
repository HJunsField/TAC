
export const CLIPBOARD_LIMIT=128*1024;
export const PASTE_LIMIT=CLIPBOARD_LIMIT-12; // reserve xterm bracket markers
const utf8=new TextEncoder();
function unsafeChar(c:string){const n=c.codePointAt(0)!;return (n<32&&n!==9&&n!==10&&n!==13)||(n>=0x7f&&n<=0x9f)||(n>=0xd800&&n<=0xdfff)||(n>=0x202a&&n<=0x202e)||(n>=0x2066&&n<=0x2069)}
export function removeUnsafe(value:string){return [...value].filter(c=>!unsafeChar(c)).join('')}
export function inspectPaste(value:string){
 if(value.length>PASTE_LIMIT)return{bytes:PASTE_LIMIT+1,lines:0,unsafe:0,bounded:false,valid:false};
 const bytes=utf8.encode(value).length,lines=1+(value.match(/\r\n|\r|\n/g)?.length??0);
 let unsafe=0;
 for(const c of value){if(unsafeChar(c))unsafe++}
 return{bytes,lines,unsafe,bounded:bytes<=PASTE_LIMIT,valid:bytes>0&&bytes<=PASTE_LIMIT&&unsafe===0}
}
export function copyBounded(text:string){return text.length<=CLIPBOARD_LIMIT&&utf8.encode(text).length<=CLIPBOARD_LIMIT}
const reviewClipboard=import.meta.env.VITE_TAC_REVIEW==='1';let fixtureClipboard=reviewClipboard?'generated review paste':'';
export const isFixtureClipboard=(fixture:boolean)=>reviewClipboard||fixture&&document.documentElement.dataset.tacG03Test==='1';
function realAllowed(fixture:boolean){return !reviewClipboard&&!fixture&&document.documentElement.dataset.tacG03Test!=='1'}
export function seedFixtureClipboard(value:string,fixture:boolean){
 if(!isFixtureClipboard(fixture)||typeof value!=='string'||value.length>CLIPBOARD_LIMIT+1024)return false;
 fixtureClipboard=value;return true
}
export function fixtureClipboardEquals(value:string,fixture:boolean){return isFixtureClipboard(fixture)&&fixtureClipboard===value}
export async function readClipboard(fixture:boolean){
 if(isFixtureClipboard(fixture))return fixtureClipboard;
 if(!realAllowed(fixture)||!navigator.clipboard?.readText)throw Error('clipboard unavailable');
 return navigator.clipboard.readText();
}
export async function writeClipboard(text:string,fixture:boolean){
 if(!copyBounded(text)||!text)throw Error('clipboard limit');
 if(isFixtureClipboard(fixture)){fixtureClipboard=text;return}
 if(!realAllowed(fixture)||!navigator.clipboard?.writeText)throw Error('clipboard unavailable');
 await navigator.clipboard.writeText(text)
}
export function clipboardEventAllowed(event:Event,fixture:boolean){
 return reviewClipboard?event.isTrusted:isFixtureClipboard(fixture)?!event.isTrusted:realAllowed(fixture)&&event.isTrusted
}
