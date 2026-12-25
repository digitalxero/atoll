import type { Peer } from '../../clients/typescript/src/index'
const ink = '#31213f'
const white = '#fffbea'
const colors = ['#ffdf69', '#ace3be', '#c9b7ff', '#ffd3ac', '#a7e5e5', '#ffb3a1', '#bcd6ff', '#f3d392']
function Pine({ x, y, scale = 1 }: { x: number; y: number; scale?: number }) {
  return (
    <g transform={'translate(' + x + ' ' + y + ') scale(' + scale + ')'}>
      <path fill="#14765c" d="M0-55 12-33H7L17-16H9L20 0H-20L-9-16H-17L-7-33H-12Z" />
      <path d="M0 6V-24" />
    </g>
  )
}
function Server({ x, y }: { x: number; y: number }) {
  return (
    <g transform={'translate(' + x + ' ' + y + ')'}>
      <path d="M3-35v-14M-23-17l-8-6m54 6 8-7" fill="none" />
      <circle cx="3" cy="-51" r="3.6" fill="#ff7957" />
      <rect x="-22" y="-37" width="44" height="38" rx="7" fill={white} />
      <rect x="-16" y="-31" width="32" height="17" rx="5" fill="#fff0cb" />
      <path d="M-9-24v2M9-24v2M-3-22q3 5 6 0m-16 14h10" fill="none" />
      <circle cx="10" cy="-7" r="2.9" fill="#fa6748" />
    </g>
  )
}
function Skyline() {
  return (
    <g>
      <path
        fill="#c9b7ff"
        d="M-5 92V63H16V78H32V52H53V71H114V57H161V39H184V74H208V55H242V77H257V65H288V52H328V102H-5Z"
      />
      <path d="M95 16V5M193 11V4M150 56V36" fill="none" />
      <path
        fill="#ffcd58"
        d="M72 94V33L96 14v80M111 94V45H133V94M177 93V24H186V13H200V24H211V93M221 94V43L246 33V94"
      />
      <path d="M83 43V77M119 56V72M188 35V72M198 35V72M232 49V75" />
      <path fill={white} d="M13 100 49 68 85 100M153 100l29-29 29 29M230 102l37-39 39 39Z" />
    </g>
  )
}
function Mountains({ tokyo }: { tokyo: boolean }) {
  return (
    <g>
      <path fill="#9e92e8" d="M-8 99 63 44 111 97 157 68 203 102 264 46 332 98Z" />
      <path fill="#9cacec" d="M32 102Q104 58 139 21H181Q212 65 292 102Z" />
      <path fill={white} d="M98 57Q126 39 139 21H181Q191 37 222 61L185 47 178 57 157 44 144 57 132 46Z" />
      {tokyo ? (
        <g fill="#fa6748">
          <path d="M60 105V51H69V105M105 105V51H114V105M47 46Q87 52 127 46L122 56H52ZM51 65H123V71H51Z" />
          <path d="M81 56H91V65H81Z" fill="#ffdf69" />
          <path d="M258 106V73M258 86l-17-15" fill="none" />
          <path
            fill="#ffadbb"
            d="M235 77c-17-4-13-23 0-23-5-12 14-19 20-12 7-17 32-11 30 3 18 0 21 21 7 25 2 12-12 18-22 11-8 12-23 9-25-2z"
          />
        </g>
      ) : (
        <>
          <Pine x={52} y={98} />
          <Pine x={75} y={100} scale={1.33} />
          <Pine x={108} y={102} scale={0.84} />
          <Pine x={235} y={102} />
          <Pine x={257} y={103} scale={1.45} />
        </>
      )}
    </g>
  )
}
export function Postcard({ peer, index }: { peer: Peer; index: number }) {
  return (
    <svg class="postcard" viewBox="0 0 320 126" aria-hidden="true" preserveAspectRatio="xMidYMid slice">
      <rect width="320" height="126" fill={colors[index % colors.length]} />
      <g stroke={ink} stroke-width="2.35" stroke-linecap="round" stroke-linejoin="round" fill="none">
        <circle cx={index === 2 ? 248 : 76} cy="39" r="23" fill={index === 1 ? '#ffde68' : '#ff7858'} />
        <path
          d="M-7 44q8-14 18-11C12 14 41 12 48 28c13-5 25 4 23 14H-7M326 39q-8-19-28-13-12-17-31 3-14-1-18 10Z"
          fill={white}
        />
        <path d="M240 13q4-5 10 1 2-6 9-5M121 14q4-5 8 0" stroke-width="2" />
        {peer.provider.toLowerCase() === 'gcp' ? (
          <Skyline />
        ) : (
          <Mountains tokyo={peer.region === 'japaneast'} />
        )}
        <path fill="#84c47c" d="M-3 84Q47 75 111 101L241 95Q289 73 324 86V126H-3Z" />
        <path fill="#44c7c0" d="M-3 106q70-11 125-1T324 101V130H-3Z" />
        <ellipse cx="160" cy="105" rx="52" ry="8.5" fill="#ffdf69" />
        <Server x={160} y={102} />
        <path d="M182 58q6-6 1-13M187 61q10-9 2-20" stroke-width="2" />
        <path d="M42 112h19m19 6h27m150-5h26m-61 5h19M8 119h18" stroke={white} />
      </g>
    </svg>
  )
}
