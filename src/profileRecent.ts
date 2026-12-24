import type {Profile} from './types';
export type RecentRow={profileId:string;order:number};
/** Only exact explicitly chosen persisted identity can be requested as a recent
 * binding; Rust normalizes/revalidates against saved storage before opening. */
export function savedBinding(source:Profile|undefined,requested:Profile):string|null{
    if(!source?.id||source.host!==requested.host||source.port!==requested.port||source.username!==requested.username)return null;
    return source.id;
}
export function duplicateName(name:string){return Array.from(name).slice(0,76).join('')+' 복제'}
export function differentIdentity(source:Profile,next:{host:string;port:number;username:string}){
    return source.host.trim().toLowerCase()!==next.host.trim().toLowerCase()||source.port!==next.port||source.username!==next.username;
}
export function recentOrder(rows:readonly RecentRow[]|undefined){
    return new Map((rows||[]).filter(r=>Number.isSafeInteger(r.order)&&r.order>0).map(r=>[r.profileId,r.order]))
}
export function isNewerCatalog(current:{revision:number;recentRevision?:number},next:{revision:number;recentRevision?:number}){
    return next.revision>=current.revision&&(next.recentRevision??0)>=(current.recentRevision??0);
}
