type PulseProps = { size: number; className?: string };

// Use the tray silhouette at every size and let each surface supply the color.
export function TaktPulse({ size, className }: PulseProps) {
  return (
    <svg aria-hidden="true" focusable="false" width={size} height={size} viewBox="0 0 24 24"
      className={className} fill="none" stroke="currentColor" strokeWidth="2.05" strokeLinecap="round" strokeLinejoin="round">
      <path d="M2.25 12h3.1c.95 0 1.35-.38 1.86-1.08l.88-1.23 2.37 9.5 3.8-14.65 2.15 5.38c.5 1.28 1.27 2.08 2.88 2.08h2.46" />
    </svg>
  );
}
