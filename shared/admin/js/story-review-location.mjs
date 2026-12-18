// Skagit County's parcel-adjusted Site Structure Address Points.
const service='https://geo.skagitcountywa.gov/server/rest/services/PortalServiceLayers/Official_Addresses_Parcel/MapServer/0/query';
const abbreviations={
 AVENUE:'AVE',BOULEVARD:'BLVD',COURT:'CT',DRIVE:'DR',HIGHWAY:'HWY',LANE:'LN',
 PLACE:'PL',ROAD:'RD',STREET:'ST',TERRACE:'TER',TRAIL:'TRL',WAY:'WAY',
 NORTH:'N',SOUTH:'S',EAST:'E',WEST:'W',NORTHEAST:'NE',NORTHWEST:'NW',
 SOUTHEAST:'SE',SOUTHWEST:'SW',APARTMENT:'UNIT',APT:'UNIT',SUITE:'UNIT',STE:'UNIT',
};
function normalize(address){
 return (address??'').toUpperCase().replace(/[.,]/g,'').replace(/#/g,' UNIT ')
  .trim().split(/\s+/).map(word=>abbreviations[word]??word).join(' ');
}

async function countyQuery(url, layer) {
 const options={credentials:'omit',referrerPolicy:'no-referrer',signal:AbortSignal.timeout(10000)};
 let response;
 try {
  response=await fetch(url,options);
 } catch (error) {
  if(error?.name==='TimeoutError')throw new Error(`Skagit County’s ${layer} lookup timed out. Retry the lookup or enter a verified location manually.`);
  throw new Error(`The browser could not reach Skagit County’s ${layer} service. Check the connection or retry later.`);
 }
 if(!response.ok)throw new Error(`Skagit County’s ${layer} service returned HTTP ${response.status}. Retry later or enter a verified location manually.`);
 let data;
 try { data=await response.json(); }
 catch { throw new Error(`Skagit County’s ${layer} service returned an unreadable response.`); }
 if(data?.error) {
  const code=Number.isInteger(data.error.code)?` (code ${data.error.code})`:'';
  throw new Error(`Skagit County rejected the ${layer} query${code}. Check the lookup fields or enter a verified location manually.`);
 }
 if(data?.exceededTransferLimit)throw new Error(`Skagit County returned only part of the ${layer} results. Narrow the lookup or verify the location manually.`);
 if(!Array.isArray(data?.features))throw new Error(`Skagit County’s ${layer} service returned no usable records.`);
 return data.features;
}

async function findAddresses({address,city,state}){
 const number=address.trim().match(/^\d+(?=\s)/)?.[0];
 if(!number)throw new Error('The street address must start with a house number, followed by the street name.');
 if(!city?.trim())throw new Error('Enter the city or postal community listed for this address.');
 if(!['WA','WASHINGTON'].includes(state?.trim().toUpperCase()))throw new Error('The county lookup needs WA or Washington in the state field.');

 const community=city.trim().toUpperCase().replace(/\s+/g,' ').replace(/\s*[-–—]\s*/g,'-');
 // Keep ordinary spaces valid for names such as Mount Vernon while accepting
 // either spelling for hyphenated names such as Sedro-Woolley.
 const communities=[...new Set([community,community.replaceAll('-',' '),community.replaceAll(' ','-')])]
  .map(name=>`'${name.replaceAll("'","''")}'`).join(',');
 const url=new URL(service);
 url.search=new URLSearchParams({
  where:`Add_Number=${number} AND (UPPER(Post_Comm) IN (${communities}) OR UPPER(Mncplty) IN (${communities}))`,
  outFields:'GeneralAddress,FullAddress,Latitude,Longitude',
  returnGeometry:'false',
  f:'json',
 }).toString();
 const features=await countyQuery(url,'address');
 if(!features.length)throw new Error(`No county address records use house number ${number} in ${city.trim()}. Check the house number and postal city.`);
 const street=normalize(address);
 const points=new Map();
 const suggestions=new Map();
 let matchedStreet=false;
 for(const {attributes} of features){
  if(!attributes)continue;
  const matchesStreet=[attributes.GeneralAddress,attributes.FullAddress].some(value=>normalize(value)===street);
  if(matchesStreet)matchedStreet=true;
  const {Latitude:latitude,Longitude:longitude}=attributes;
  if(Number.isFinite(latitude)&&Math.abs(latitude)<=90&&Number.isFinite(longitude)&&Math.abs(longitude)<=180){
   const countyAddress=attributes.FullAddress || attributes.GeneralAddress;
   const label=[countyAddress || address.trim(),city.trim(),state.trim()].join(', ');
   const point={latitude,longitude,label};
   const key=latitude.toFixed(5)+','+longitude.toFixed(5);
   if(matchesStreet)points.set(key,point);
   else if(countyAddress)suggestions.set(label+key,point);
  }
 }
 if(!matchedStreet){
  const count=features.length;
  const message=`The county found ${count} address ${count===1?'record':'records'} with that house number and city, but the street differs. Check the street spelling, direction, suffix, and unit number.`;
  if(suggestions.size)throw new CountyAddressSelection([...suggestions.values()],message);
  throw new Error(message);
 }
 if(!points.size)throw new Error('The county matched the street address but returned no usable coordinates.');
 return [...points.values()];
}

const roadService = 'https://geo.skagitcountywa.gov/server/rest/services/TransportationUtilities/StormwaterMap/MapServer/29/query';
const sqlString = value => "'" + value.replaceAll("'", "''") + "'";

async function findIntersections(request, anchor) {
 const names = anchor ? [] : [request.street, request.crossStreet].map(normalize);
 const variants = anchor ? [] : [request.street, request.crossStreet].map(name => name.trim().toUpperCase());
 const query = new URLSearchParams({
  where: anchor ? 'FULLNAME IS NOT NULL' : 'UPPER(FULLNAME) IN (' + [...new Set([...names, ...variants])].map(sqlString).join(',') + ')',
  outFields: 'FULLNAME,ROADLEVEL', outSR: '4326', returnGeometry: 'true', f: 'json',
 });
 if (anchor) {
  const lat = Math.round(anchor.latitude * 100) / 100, lon = Math.round(anchor.longitude * 100) / 100;
  query.set('geometry', [lon - .02, lat - .015, lon + .02, lat + .015].map(n => n.toFixed(3)).join(','));
  query.set('inSR', '4326');
  query.set('geometryType', 'esriGeometryEnvelope');
 }
 const features = await countyQuery(roadService + '?' + query,'road');
 const matchedRoads = new Set();
 const junctions = new Map();
 for (const feature of features) {
  const label = feature.attributes?.FULLNAME?.trim();
  if (!label || (!anchor && !names.includes(normalize(label)))) continue;
  matchedRoads.add(normalize(label));
  for (const path of feature.geometry?.paths ?? []) {
   for (const [longitude, latitude] of path) {
    if (!Number.isFinite(latitude) || !Number.isFinite(longitude)) continue;
    const distance = anchor ? 111195 * Math.hypot(latitude - anchor.latitude,
     (longitude - anchor.longitude) * Math.cos(anchor.latitude * Math.PI / 180)) : 0;
    if (anchor && (distance < 30 || distance > 800)) continue;
    const key = [longitude.toFixed(6), latitude.toFixed(6), feature.attributes.ROADLEVEL ?? 0].join(',');
    const junction = junctions.get(key) ?? {latitude, longitude, distance, roads: new Map()};
    junction.roads.set(normalize(label), label);
    junctions.set(key, junction);
   }
  }
 }
 if(!anchor){
  const missing=[request.street,request.crossStreet].filter(name=>!matchedRoads.has(normalize(name)));
  if(missing.length)throw new Error(`The county road layer did not match ${missing.join(' or ')}. Check the street suffix and direction.`);
 }
 const crossings=[...junctions.values()].filter(point => point.roads.size >= 2);
 if(!crossings.length)throw new Error(anchor
  ? 'The county matched the address, but no named crossing was found nearby. Enter a verified intersection manually.'
  : 'The county matched both streets, but their road records do not show a shared crossing. Verify the intersection or enter its coordinates manually.');
 return crossings
  .sort((a, b) => a.distance - b.distance).slice(0, 8)
  .map(({latitude, longitude, roads}) => ({
   label: [...roads.values()].sort().join(' & '),
   latitude: Number(latitude.toFixed(6)), longitude: Number(longitude.toFixed(6))
  }));
}

export class CountyAddressSelection extends Error {
 constructor(matches, message = 'The county matched multiple address points. Choose the correct address point to look for a nearby crossing.') {
  super(message);
  this.matches=matches;
 }
}

export function resolveNearbyStoryCrossings(addressPoint) {
 return findIntersections({},addressPoint);
}

export async function resolveStoryReviewLocation(request) {
 if (request.kind === 'intersection') {
  const streets=[request.street,request.crossStreet].map(normalize);
  if(streets.some(street=>!street)||streets[0]===streets[1])throw new Error('Enter two different street names to look up a crossing.');
  return findIntersections(request);
 }
 const addresses = await findAddresses(request);
 if (request.precision !== 'nearby') return addresses;
 if (addresses.length > 1) throw new CountyAddressSelection(addresses);
 return resolveNearbyStoryCrossings(addresses[0]);
}
