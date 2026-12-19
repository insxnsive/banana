import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {installEnv} from './env.mjs';
import {search,cardsPerRow,textScore} from '../../ui/js/logic/searchRanking.js';
import {fieldTag,localGenres,parseSearchQuery,parseYearFilter,removeFieldTag,suggestions} from '../../ui/js/logic/searchDiscovery.js';

const env=installEnv();
const {resultsHtml,searchKeys} = await import('../../ui/js/views/search.js');
const load = name => JSON.parse(readFileSync(new URL('./search/'+name+'.json',import.meta.url)));
const data=load('demo-catalog'), expected=load('expected-results');
const S=(id,title,artist,album,pop=0,src='apple')=>({id,title,artist,album,time:'3:00',pop,src});
const CAT=(songs,artists=[],albums=[],playlists=[])=>({songs,artists,albums,playlists});

test('search follows all board results, source-specific hits, accents and widths',()=>{
 for(const {query,source,top,counts,...lists} of expected.cases){
  const r=search(data,query,source);
  assert.equal(r.top && r.top.kind+':'+r.top.id,top);
  assert.deepEqual(r.counts,counts);
  for(const [key,ids] of Object.entries(lists)) assert.deepEqual(r[key].map(x=>x.id+(x.hits===undefined?'':'('+x.hits+')')),ids);
 }
 for(const [width,n] of expected.cardsPerRow) assert.equal(cardsPerRow(width),n);
 assert.equal(cardsPerRow(90),1);
});
test('multi-word queries match across title, artist and album in any word order or with extra words',()=>{
 const fixture={
  songs:[
   {id:'runaway',title:'Runaway (feat. Pusha T)',artist:'Kanye West & Pusha T',album:'My Beautiful Dark Twisted Fantasy',time:'4:16',src:'apple',pop:30},
   {id:'cover',title:'Kanye West (Runaway)',artist:'Nikita Kondrashev',album:'Kanye West (Runaway) - Single',time:'4:16',src:'apple',pop:28},
   {id:'aurora',title:'Runaway',artist:'AURORA',album:'All My Demons Greeting Me as a Friend',time:'3:48',src:'apple',pop:10},
  ],
  artists:[{id:'kanye',name:'Kanye West',srcs:['apple'],pop:30},{id:'nikita',name:'Nikita Kondrashev',srcs:['apple'],pop:20}],
  albums:[{id:'mbdtf',title:'My Beautiful Dark Twisted Fantasy',artist:'Kanye West',src:'apple',pop:30},{id:'coverAlbum',title:'Kanye West (Runaway) - Single',artist:'Nikita Kondrashev',src:'apple',pop:20}],
  playlists:[{id:'kw',name:'Kanye West Essentials',owner:'Apple Music',songs:[],total:null,src:'apple',pop:24}],
 };
 for(const query of ['Runaway Kanye','kanye runaway','Runaway Kanye clean']){
  const r=search(fixture,query,'all');
  assert.equal(r.top && r.top.kind+':'+r.top.id,'song:runaway',query);
  assert.deepEqual(r.songs.map(s=>s.id),['runaway','cover','aurora'],query+' ranks the intended song above the cover');
  assert.ok(r.counts.songs>0&&r.counts.artists>0&&r.counts.albums>0&&r.counts.playlists>0,query+' populates every tab');
 }
 assert.equal(search(fixture,'Runaway Kanye','spotify').counts.songs,0,'source filters still exclude items from other services');
 assert.ok(textScore('Runaway Kanye','kanye runaway')>0,'reordered words match inside one name');
});
test('His World ranks the Apple-first Sonic original above exact-title covers',()=>{
 const r=search(data,'His World','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'song:s1');
 assert.equal(r.songs[0].id,'s1');
 const ids=r.songs.map(s=>s.id);
 for(const cover of ['s2','s3','s6','s11']){
  assert.ok(ids.includes(cover),cover+' is still found');
  assert.ok(ids.indexOf('s1')<ids.indexOf(cover),cover+' stays below the intended Sonic version');
 }
});
test('artist-name queries rank every song by that artist above partial title matches, regardless of plays',()=>{
 const floyd=CAT([
  S('Time','Time','Pink Floyd','The Dark Side of the Moon',0,'local'),
  S('Money','Money','Pink Floyd','The Dark Side of the Moon',0,'local'),
  S('PinkPony','Pink Pony Club','Chappell Roan','Midwest Princess',30,'local'),
  S('WestCoast','West Coast','Lana Del Rey','Ultraviolence',30,'apple'),
 ], [{id:'floyd',name:'Pink Floyd',srcs:['local'],pop:5},{id:'kanye',name:'Kanye West',srcs:['apple'],pop:30}]);
 let r=search(floyd,'Pink Floyd','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:floyd');
 assert.deepEqual(r.songs.map(s=>s.id),['Time','Money','PinkPony'],'full artist matches beat a higher-played partial title match');
 r=search(floyd,'Kanye West','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:kanye');
 assert.deepEqual(r.songs.map(s=>s.id),['WestCoast'],'West Coast only matches one of the two words');
 const kanye=CAT([
  S('Stronger','Stronger','Kanye West','Graduation',0),
  S('Heartless','Heartless','Kanye West','808s & Heartbreak',0),
  S('WestCoast','West Coast','Lana Del Rey','Ultraviolence',30),
 ], [{id:'kanye',name:'Kanye West',srcs:['apple'],pop:30}]);
 r=search(kanye,'Kanye West','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:kanye');
 assert.deepEqual(r.songs.map(s=>s.id),['Stronger','Heartless','WestCoast'],'Kanye\'s own songs rank above a higher-played partial title match');
});

test('short stop words and mid-word substrings never qualify an item on their own',()=>{
 const songs=[
  S('InTheEnd','In the End','Linkin Park','Hybrid Theory',0,'local'),
  S('Billie','Billie Jean','Michael Jackson','Thriller',0,'local'),
  S('Runaway','Runaway','AURORA','Friend',0,'local'),
  S('Something','Something','The Beatles','Abbey Road',0,'local'),
  S('Viking','Viking','Other','X',0,'local'),
 ];
 const c=CAT([...songs,S('Want','I Want It That Way','Backstreet Boys','Millennium',0,'local'),S('Stairs','Stairway','Led Zeppelin','IV',0,'local')],
  [],[],[{id:'Training',name:'Training',src:'library',songs:[],pop:30}]);
 let r=search(c,'In the End','all');
 assert.deepEqual(r.songs.map(s=>s.id),['InTheEnd'],'only the real title matches; in/end inside other words and a Training playlist do not');
 assert.equal(r.others.length,0,'stop words alone never qualify the Training playlist');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'song:InTheEnd');
 r=search(c,'I want it','all');
 assert.deepEqual(r.songs.map(s=>s.id),['Want'],'Billie Jean and Stairway are not matches for short words');
 assert.equal(textScore('Viking','in'),0);
 assert.equal(textScore('Friend','en'),0,'two-letter Latin queries do not match inside words');
 assert.equal(textScore('Training','in'),0);
 assert.equal(search(CAT([S('runaway','Runaway','AURORA','Friend',0,'local')]),'In the End','all').songs.length,0,'the whole phrase in the end still does not match Friend');
});

test('contains matching finds languages without spaces and inner word matches as a low full hit',()=>{
 const jp=CAT([S('sekai','世界','Artist','Album',28),S('shin','新世界より','Artist','Album',30)]);
 let r=search(jp,'世界','all');
 assert.deepEqual(r.songs.map(s=>s.id),['sekai','shin'],'the exact title ranks above the inner contains hit');
 assert.equal(textScore('世界','世界'),100);
 const angel=CAT([S('angel','残酷な天使のテーゼ','高橋洋子','NEON',30)]);
 r=search(angel,'天使','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'song:angel','a Japanese query with no spaces still finds its song');
 assert.equal(textScore('残酷な天使のテーゼ','天使'),40);
 assert.equal(textScore('Supersonic','sonic'),40,'longer Latin queries keep whole-query contains matching');
 assert.equal(textScore('Something','in'),0);
 assert.equal(textScore('Friend','it'),0);
});

test('local self-titled exact artists get the same localExact bonus as their albums and songs and keep top result',()=>{
 const art=(name,pop)=>({id:name,name,srcs:['local'],pop});
 const alb=(title,artist,pop)=>({id:title,title,artist,src:'local',pop});
 let r=search(CAT([S('e','Enter Sandman','Metallica','Metallica',5,'local')],[art('Metallica',5)],[alb('Metallica','Metallica',5)]),'Metallica','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:Metallica','the exact local artist keeps top result over the self-titled album');
 assert.equal(r.artists.find(a=>a.id==='Metallica').score,r.albums[0].score,'the local exact artist gets the same bonus as the album');
 r=search(CAT([S('i','Iron Maiden','Iron Maiden','Iron Maiden',5,'local')],[art('Iron Maiden',5)],[alb('Iron Maiden','Iron Maiden',5)]),'Iron Maiden','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:Iron Maiden','the exact local artist keeps top result over the self-titled song');
 assert.equal(r.artists[0].score,r.songs[0].score);
});

test('stop words in a title do not count as title hits and artist-only songs keep their 35-point bonus',()=>{
 const beatles=CAT([
  S('y','Yesterday','The Beatles','Help!',30),
  S('l','Let It Be','The Beatles','Let It Be',28),
  S('w','The Long and Winding Road','The Beatles','Let It Be',2),
 ], [{id:'beatles',name:'The Beatles',srcs:['apple'],pop:30}]);
 let r=search(beatles,'The Beatles','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:beatles');
 assert.deepEqual(r.songs.map(s=>s.id),['y','l','w'],'Yesterday and Let It Be rank above The Long and Winding Road');
 const withoutThe=CAT([S('y','Yesterday','The Beatles','Help!',30)], [{id:'beatles',name:'The Beatles',srcs:['apple'],pop:28}]);
 r=search(withoutThe,'Beatles','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'artist:beatles','The Beatles artist ranks over Yesterday for Beatles');
});

test('an album holding a matching song still keeps its own title and artist score',()=>{
 const c=CAT([S('song','Runaway','Kanye West','Runaway - Single',30)], [], [
  {id:'rightAlbum',title:'Runaway - Single',artist:'Kanye West',src:'apple',pop:30},
  {id:'wrongAlbum',title:'Runaway Train',artist:'Soul Asylum',src:'apple',pop:28},
 ]);
 const r=search(c,'Runaway Kanye','all');
 assert.equal(r.top&&r.top.kind+':'+r.top.id,'song:song');
 assert.deepEqual(r.albums.map(a=>a.id),['rightAlbum','wrongAlbum'],'the album whose title and artist cover both words beats Runaway Train');
});

test('local exact titles beat higher-played prefix titles while Apple keeps its shelf-order tie',()=>{
 const local=CAT([S('exact','Hello','Adele','25',0,'local'),S('prefix','Hello Kitty','Avril Lavigne','AL',5,'local')]);
 assert.deepEqual(search(local,'Hello','all').songs.map(s=>s.id),['exact','prefix']);
 const apple=CAT([S('hello','Hello','Adele','25',0,'apple'),S('kitty','Hello Kitty','Avril Lavigne','AL',5,'apple')]);
 assert.deepEqual(search(apple,'Hello','all').songs.map(s=>s.id),['kitty','hello'],'Apple shelf order still breaks a near-exact tie');
});

test('focused recent-search chip and remove controls draw an inset ring inside the clipped chip row',()=>{
 const css=readFileSync(new URL('../../ui/styles/search.css',import.meta.url),'utf8');
 assert.match(css,/\.findRecent \.findRecentChip:focus-visible\{[^}]*outline:2px solid var\(--text\);outline-offset:-2px/);
 assert.match(css,/\.findRecent \.findRecentRemove:focus-visible\{[^}]*outline:2px solid var\(--text\);outline-offset:-2px/);
});

test('All removes top from rows, links details and exposes queue actions',()=>{
 const html=resultsHtml('His World',data,6);
 assert.equal(html.split('data-fk="find-song-s2-false"').length,2);
 assert.match(html,/data-act="playTop" data-ctx="search"/);
 assert.match(html,/data-route="artist"/);
 assert.match(html,/data-cols="6"/);
 assert.equal((html.match(/data-song=/g)||[]).length,4);
 assert.doesNotMatch(resultsHtml('crush',data,6),/<h2>Artists/);
});
test('tabs include top, group playlists, disable zeros and fall back to All',()=>{
 const html=resultsHtml('His World',data,8,'all','playlists');
 assert.match(html,/Your playlists[^]*From your services/);
 assert.match(html,/data-route="playlist"/);
 assert.match(resultsHtml('His World',data,8,'all','songs'),/data-song="s2"/);
 const empty=resultsHtml('zzzz',data,8,'spotify','albums');
 assert.match(empty,/Nothing from Spotify/);
 assert.match(empty,/data-tab="all" aria-selected="true" tabindex="0"/);
 assert.equal((empty.match(/disabled/g)||[]).length,4);
 assert.equal(searchKeys({target:{dataset:{}},key:'ArrowRight'}),false);
});

for (const expanded of [false,true]) test('source privacy for '+(expanded?'appleBrowse':'appleSearch'),async t=>{
 const {onBridge}=await import('../../ui/js/host.js');
 const {setRoute}=await import('../../ui/js/router.js');
 const {loadLibrary}=await import('../../ui/js/state.js');
 const {DEMO}=await import('../../ui/js/demo.js');
 const {selectSource,onSearchInput,searchAction}=await import('../../ui/js/views/search.js');
 const {renderView}=await import('../../ui/js/views/index.js');
 t.mock.timers.enable({apis:['setTimeout']});
 loadLibrary(DEMO);
 setRoute({name:'search',q:''});
 onBridge({op:'appleStatus',payload:{state:'connected'}});
 onBridge({op:'appleBrowseState',payload:{generation:expanded?3:2,provider:'appleMusic',enabled:{search:expanded}}});
 const requests=()=>env.take().map(([op])=>op).filter(op=>op==='appleBrowse'||op==='appleSearch');
 const op=expanded?'appleBrowse':'appleSearch';
 env.take();
 onSearchInput('public'+expanded);
 t.mock.timers.tick(250);
 assert.deepEqual(requests(),[op]);
 onSearchInput('pending');
 t.mock.timers.tick(100);
 selectSource('local');
 t.mock.timers.tick(300);
 assert.deepEqual(requests(),[]);
 for (const id of ['local','spotify','soundcloud']) {
  selectSource(id);
  onSearchInput('private '+id);
  renderView({keepFocus:true});
  renderView();
  searchAction('findRetry',{});
  t.mock.timers.tick(300);
  assert.ok(env.calls.some(([name,p])=>name==='search' && p.query==='private '+id));
  assert.deepEqual(requests(),[]);
 }
 selectSource('apple');
 t.mock.timers.tick(250);
 assert.deepEqual(requests(),[op]);
 onSearchInput('');
 selectSource('all');
 onBridge({op:'appleStatus',payload:{state:'signedOut'}});
});

test('expanded Apple search scopes covers and actions to a generation and keeps 25 results',async()=>{
 const {onBridge}=await import('../../ui/js/host.js');
 const {setRoute}=await import('../../ui/js/router.js');
 const {loadLibrary}=await import('../../ui/js/state.js');
 const {DEMO}=await import('../../ui/js/demo.js');
 const {requestCatalog,AB,colOf}=await import('../../ui/js/appleBrowse.js');
 const {browsePayload}=await import('../../ui/js/logic/appleWire.js');
 const {viewSearch,searchAction}=await import('../../ui/js/views/search.js');
 loadLibrary(DEMO);
 const provider='appleMusic',generation=5,view='search',collection={provider,key:'k7',revision:0};
 const ref=(kind,id)=>({provider,kind,id,namespace:'catalog'});
 const card=(kind,n)=>({kind:'card',reference:ref(kind,'d'+n),catalogId:String(n),title:'Example '+kind+n,year:2025,artKey:'d'+n});
 const shelf=(n,items)=>({kind:'shelf',title:'Localized',reference:ref('shelf','s'+n),items});
 const row={kind:'song',occurrenceKey:'w4',position:0,availability:'playable',track:{identity:{catalog:'100'},title:'Example song',artist:'Example artist1',durationMs:90000}};
 const calls=[];
 window.banana.appleBrowse=p=>calls.push(p);
 const emit=(op,payload)=>onBridge({op,payload});
 setRoute({name:'search',q:'Example'});
 emit('appleStatus',{state:'connected'});
 emit('appleBrowseState',{generation,provider,enabled:{search:true,albumTracks:true,playlistTracks:true}});
 assert.equal(browsePayload(view,null,null,false,'\n'),null);
 assert.equal(browsePayload(view,null,null,false,'a'.repeat(257)),null);
 requestCatalog('Old');
 requestCatalog('Example');
 assert.deepEqual(calls.at(-1),{view,query:'Example',refresh:false});
 const page={id:calls.length,provider,generation,collection,view,items:[shelf(1,[row,row]),shelf(2,[card('artist',1)]),shelf(3,Array.from({length:30},(_,i)=>card('album',i+2))),shelf(4,[card('playlist',50)])]};
 emit('appleBrowsePage',{...page,id:page.id-1});
 assert.equal(colOf(view).state,'loading');
 emit('appleBrowsePage',page);
 assert.equal(colOf(view).items[2].items.length,25);
 const art_url='/art/'+'a'.repeat(32)+'.jpg';
 const art={generation,provider,collection,resource_id:'d2',art_key:'d2',art_url};
 emit('appleBrowseArt',{...art,generation:4});
 assert.ok(!viewSearch('Example').includes(art_url));
 emit('appleBrowseArt',art);
 const html=viewSearch('Example');
 assert.ok(html.includes(art_url));
 assert.match(html,/data-route="appleArtist" data-id="1"/);
 assert.match(html,/2025/);
 assert.match(html,/Example playlist50/);
 assert.match(html,/data-tab="songs"[^>]*>Songs<span>1</);
 const ai=[...AB.reg].find(([,x])=>x.ref?.kind==='album')[0];
 searchAction('findOpen',{dataset:{ai}});
 assert.equal(searchAction('findOpen',{dataset:{ai}}),true);
 assert.equal(calls.at(-1).view,'albumTracks');
 assert.equal(calls.at(-1).detail.id,'d2');
 emit('appleStatus',{state:'signedOut'});
 assert.equal(colOf(view),null);
});

test('recent searches can be removed individually and cleared without starting a search',async t=>{
 const {onBridge}=await import('../../ui/js/host.js');
 const {setRoute}=await import('../../ui/js/router.js');
 const {loadLibrary}=await import('../../ui/js/state.js');
 const {DEMO}=await import('../../ui/js/demo.js');
 const {onSearchInput,searchAction}=await import('../../ui/js/views/search.js');
 t.mock.timers.enable({apis:['setTimeout']});
 loadLibrary(DEMO);
 env.el('#q').value='';
 setRoute({name:'search',q:''});
 onBridge({op:'appleStatus',payload:{state:'connected'}});
 onBridge({op:'appleBrowseState',payload:{generation:9,provider:'appleMusic',enabled:{search:true}}});
 // Start from an empty list even if an earlier test left recent searches behind.
 searchAction('findRecentClear',{dataset:{}});
 env.take();
 for(const term of ['first query','second query','third query']){
  onSearchInput(term);
  t.mock.timers.tick(800);
 }
 env.el('#q').value='';
 onSearchInput('');
 env.take();
 const requests=()=>env.calls.filter(([op])=>op==='search'||op==='appleBrowse'||op==='appleSearch');
 let html=env.el('#view').innerHTML;
 assert.match(html,/<h2 id="recentHeading">Recent searches<\/h2>/);
 assert.match(html,/data-act="findRecentClear"[^>]*aria-label="Clear all recent searches"/);
 assert.match(html,/data-act="findRecent" data-id="third query"/);
 assert.match(html,/data-act="findRecentRemove" data-id="third query"[^>]*aria-label="Remove third query from recent searches"/);
 assert.equal(requests().length,0,'showing and editing recent searches sends no search or Apple request');
 assert.equal(searchAction('findRecentRemove',{dataset:{id:'second query'}}),true);
 html=env.el('#view').innerHTML;
 assert.doesNotMatch(html,/data-id="second query"/);
 assert.match(html,/data-id="third query"/);
 assert.match(html,/data-id="first query"/);
 assert.equal(env.el('#q').value,'');
 assert.equal(requests().length,0,'removing a recent search never starts a search');
 assert.equal(searchAction('findRecentRemove',{dataset:{id:'not there'}}),true);
 assert.equal(requests().length,0);
 assert.equal(searchAction('findRecentClear',{dataset:{}}),true);
 html=env.el('#view').innerHTML;
 assert.doesNotMatch(html,/Recent searches/);
 assert.doesNotMatch(html,/findRecent/);
 assert.equal(env.el('#q').value,'');
 assert.equal(requests().length,0,'clearing all recent searches never starts a search');
 onBridge({op:'appleStatus',payload:{state:'signedOut'}});
});
