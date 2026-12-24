export type Pin={host:string;port:number;algorithm:string;fingerprint:string};
export type Listing={entries:Pin[];capped:boolean;canMutate:boolean};
export type PreviewRow={id:string;pin:Pin;status:'new'|'same'|'replace';previousFingerprint:string|null};
export type ImportReview={token:string;rows:PreviewRow[];exactDuplicates:number};
export type DeleteReview={token:string;pin:Pin};
export type Selection={id:string;typed_previous:string|null};
export const MAX_FILE_BYTES=1024*1024,PAGE_SIZE=40;
export function pinIdentity(pin:Pin){return JSON.stringify([pin.host,pin.port,pin.fingerprint])}
export function filteredPins(data:readonly Pin[],query:string){const q=query.trim().toLowerCase();return data.filter(p=>!q||[p.host,String(p.port),p.host+':'+p.port,p.algorithm,p.fingerprint].some(v=>v.toLowerCase().includes(q)))}
export function selectedForImport(rows:readonly PreviewRow[],choices:Readonly<Record<string,string>>):Selection[]|null{
    const result:Selection[]=[];
    for(const row of rows){
        if(!Object.prototype.hasOwnProperty.call(choices,row.id))continue;
        const previous=choices[row.id];
        if(row.status==='replace'&&(!row.previousFingerprint||previous!==row.previousFingerprint))return null;
        result.push({id:row.id,typed_previous:row.status==='replace'?previous:null});
    }
    return result.length?result:null;
}
