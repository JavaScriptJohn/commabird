import { Bird } from './brand';
import './perch.css';

/** A reusable landscape for the home, setup and share screens. The feet
 * sit on the same branch at every size. Only the scenery stretches. */
export function Perch({ listening = false }: { listening?: boolean }) {
  return (
    <div className={`perch${listening ? ' listening' : ''}`} aria-hidden="true">
      <div className="sun" />
      <svg className="woods" viewBox="0 0 420 260" preserveAspectRatio="none" fill="none">
        <g className="day" fill="#fff" opacity=".83">
          <path d="M11 70q8-9 21-7c8-20 36-21 47-8q23-3 31 9l50 6Z" />
          <path d="M307 95q7-7 17-5 12-18 34-15 12-18 31-8 9-26 32-20v46Z" />
          <path d="M107 110q5-5 17-6 15-20 36-7 15-1 21 7l39 7Z" />
        </g>
        <g className="night" fill="#fff8cf">
          {[[50,90],[98,33],[167,70],[202,29],[370,70],[341,119],[397,90],[81,143],[148,118],[372,19]].map(([x,y], i) =>
            <circle key={x} cx={x} cy={y} r={i % 3 === 1 ? 2 : 1} />)}
        </g>
        <g className="glints" fill="var(--spark)">
          {[[138,93,0.7],[219,44,0.55],[359,110,0.9],[381,36,0.65],[117,177,0.5]].map(([x,y,s]) =>
            <path key={x} transform={`translate(${x} ${y}) scale(${s})`} d="M0 -11Q1 -1 8 0Q1 1 0 11Q-1 1 -8 0Q-1 -1 0 -11" />)}
        </g>
        <g stroke="var(--distance)" strokeWidth="2" strokeLinecap="round">
          <path d="M85 112q8-2 11 4 2-8 11-10m-39 21q6-2 9 2 0-5 8-7m76-81q6-1 8 3 1-5 7-7" />
        </g>
        <path fill="var(--far)" d="M0 145Q35 132 77 149Q98 151 133 134T199 130Q224 141 260 142Q309 119 332 135T380 127T420 104V260H0Z" />
        <path fill="var(--middle)" d="M0 174Q40 169 80 163T152 162Q212 172 226 155T314 154Q368 168 420 128V260H0Z" />
        <path fill="var(--water)" d="M0 181Q88 175 164 177L420 174V260H0Z" />
        <g stroke="var(--shine)" strokeWidth="2.3" strokeLinecap="round" opacity=".9">
          <path d="M102 186h73m-87 7h41m43-1h33m-51 7h21m-63 3h15m56 8h18m-45 5h10m-13 4h7" />
        </g>
        <path fill="var(--near)" d="M0 153Q18 142 44 150Q74 154 110 172L184 180Q93 182 0 216ZM420 107Q399 121 381 141Q362 159 313 171L282 182H420Z" />
        <g fill="var(--near)">
          {[[39,170,0.9],[65,164,0.54],[79,165,0.45],[113,175,0.35],[120,175,0.5],[137,178,0.26],[148,178,0.35],[353,167,0.54],[367,161,0.73],[391,149,0.88],[405,128,0.55],[418,126,1.3]].map(([x,y,s]) =>
            <path key={x} transform={`translate(${x} ${y}) scale(${s})`} d="M0 -63L-10 -38L-6 -40L-15 -22L-9 -25L-18 -6L-3 -10L-2 6H2L3 -10L18 -6L9 -25L15 -22L6 -40L10 -38Z" />)}
        </g>
        <path fill="var(--bank)" d="M0 217Q105 182 197 235Q306 266 420 154V260H0Z" />
        <path fill="var(--foliage)" d="M0 210Q71 187 120 233Q190 235 218 260H0ZM247 260Q313 218 363 229Q389 180 420 189V260Z" />
        {/* The twig curves up beneath the feet, then underneath the leaves. */}
        <path fill="var(--wood)" d="M420 197Q362 195 281 206Q227 210 192 200L161 182L175 199L144 198Q166 204 187 205Q263 232 339 221L420 225Z" />
        <path fill="var(--bark)" d="M420 197Q362 195 281 206Q227 210 192 200Q230 218 312 209Q364 201 420 209Z" />
        <path fill="var(--wood)" d="M330 210Q353 203 378 163Q372 187 351 211ZM327 215Q311 238 268 243Q299 243 331 229L351 218Z" />
        <ellipse fill="#351600" cx="263" cy="210" rx="41" ry="4" opacity=".28" />
        <g fill="var(--leaf)">
          <path d="M364 186Q339 172 353 151Q367 160 364 186ZM372 174Q368 152 390 145Q392 165 372 174ZM364 189Q379 171 400 182Q387 197 364 189Z" />
          <path d="M172 195Q144 193 139 170Q161 169 172 195ZM179 201Q153 218 142 203Q160 196 179 201ZM296 239Q286 220 264 232Q275 246 296 239Z" />
        </g>
        <g fill="var(--leaf-light)">
          <path d="M368 186Q384 166 400 182Q383 179 368 186ZM139 170Q161 169 172 195Q150 172 139 170Z" />
          <path d="M316 233Q302 262 274 256Q283 242 316 233ZM389 201Q397 168 422 164Q417 195 389 201Z" />
        </g>
        <path fill="var(--thicket)" d="M312 261Q322 240 351 245Q307 232 308 215Q337 215 359 237Q347 216 356 209Q379 211 390 236Q375 204 394 189Q405 207 405 225Q409 207 421 207V261Z" />
        <path fill="var(--thicket)" d="M58 261Q50 222 29 207Q67 211 83 242Q74 217 95 198Q100 213 98 229Q112 214 134 214Q134 239 102 245Q154 214 181 243Q165 253 144 255Q193 246 224 261Z" />
        <g stroke="var(--leaf-light)" strokeWidth="2.5" strokeLinecap="round">
          <path d="M108 260Q110 231 97 221M162 260Q151 221 179 215M393 260Q373 233 385 216M414 260Q398 241 413 231" />
        </g>
        {[[97,219,1],[180,215,0.86],[151,235,0.6],[386,213,1.12],[414,229,0.74],[402,245,0.64]].map(([x,y,s]) => (
          <g key={x} transform={`translate(${x} ${y}) scale(${s})`}>
            <path fill="var(--petals)" d="M0-4C-8-13-12-2-5 0C-13 4-5 12 0 5C4 13 12 5 5 1C14-2 7-12 2-5Q1-7 0-4Z" />
            <circle r="3.5" fill="#ffaf1d" />
          </g>
        ))}
      </svg>
      <Bird className="singer" size={188} />
    </div>
  );
}
