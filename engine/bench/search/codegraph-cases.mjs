// codegraph's own 12 cases and pass rule (at least half of the expected names), asked of codescope
import {createRequire} from 'module'; import {execFileSync} from 'child_process'
const {testCases}=createRequire(import.meta.url)('/tmp/cs-review/cgeval/test-cases.js'); const B=process.argv[2]
for(const all of [false,true]){let ok=0,rec=0
for(const t of testCases){let o='';const s=Date.now();try{o=execFileSync(B,['find',t.query,...(all?['--all']:[])],{cwd:'/tmp/cs-review/es',encoding:'utf8',maxBuffer:1e8})}catch(e){o=e.stdout||''}
const names=[...o.matchAll(/^\s*\S+:\d+ (\S+) \(/gm)].map(m=>m[1].split('.').pop().toLowerCase()).slice(0,t.api==='searchNodes'?10:80)
const miss=t.expectedSymbols.filter(x=>!names.includes(x.toLowerCase()));const r=1-miss.length/t.expectedSymbols.length;rec+=r;ok+=r>=.5
console.log((r>=.5?'PASS':'FAIL'),t.id.padEnd(32),r.toFixed(2),Date.now()-s+'ms','missed',miss.join(','))}
console.log(all?'up to 40':'up to 12',ok+' of 12, recall',(rec/12).toFixed(2))}
