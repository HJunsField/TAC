// Pure review selection only; native parses/normalizes and owns ephemeral single-use token.
export type ImportRow={rowId:string;line:number;name:string;host:string;port:number;username:string};
export type ImportIssue={line:number;reason:string;fatal:boolean};
export type ImportPreview={token:string|null;expectedRevision:number;remainingSlots:number;rows:ImportRow[];issues:ImportIssue[]};
export type ImportCommit={token:string;expectedRevision:number;selectedRowIds:string[];confirmed:true};
const bounded=(v:number,min:number,max:number)=>Number.isSafeInteger(v)&&v>=min&&v<=max;
export function selectedImport(preview:ImportPreview,currentRevision:number,selectedIds:string[],confirmed:boolean):ImportCommit|null{
 if(confirmed!==true||!preview.token||!bounded(preview.expectedRevision,0,Number.MAX_SAFE_INTEGER)||currentRevision!==preview.expectedRevision||!bounded(preview.remainingSlots,0,64)||!Array.isArray(selectedIds)||selectedIds.length===0||selectedIds.length>preview.remainingSlots||preview.rows.length>64||preview.issues.some(x=>x.fatal))return null;
 const ids=new Set(preview.rows.map(r=>r.rowId));if(ids.size!==preview.rows.length||new Set(selectedIds).size!==selectedIds.length||selectedIds.some(id=>typeof id!=='string'||!ids.has(id)))return null;
 // Preserve exact native row order and a snapshot of only selected review IDs.
 return {token:preview.token,expectedRevision:preview.expectedRevision,selectedRowIds:preview.rows.filter(r=>selectedIds.includes(r.rowId)).map(r=>r.rowId),confirmed:true}
}
