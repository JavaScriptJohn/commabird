import chick from '../src-tauri/icons/128x128.png';
import portrait from '../src-tauri/icons/icon.png';
import './brand.css';

/** Always paired with a label. Use a larger source for the illustrated scenes. */
export function Bird({ size = 36, className = '' }: { size?: number; className?: string }) {
  return <img className={`bird ${className}`} width={size} height={size} src={size > 56 ? portrait : chick} alt="" aria-hidden="true" draggable={false} />;
}

export function Wordmark() {
  return (
    <div className="brand">
      <Bird size={40} />
      <span>CommaBird</span>
    </div>
  );
}

/** A static voiceprint, separate from the meters driven by actual audio. */
export function Voiceprint() {
  return (
    <span className="voiceprint" aria-hidden="true">
      {[5, 9, 16, 10, 6, 13, 23, 18, 10, 13, 7, 16, 22, 11, 7, 11, 5].map((height, i) => (
        <i key={i} style={{ height }} />
      ))}
    </span>
  );
}

export function ExamplePill() {
  return (
    <div className="example-pill" aria-hidden="true">
      <Bird size={32} />
      <Voiceprint />
      <span className="record-dot" />0:03
    </div>
  );
}
