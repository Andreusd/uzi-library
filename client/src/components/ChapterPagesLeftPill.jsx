import React from 'react';

/**
 * Modern floating pill indicator showing remaining pages until next chapter,
 * styled after Apple Books (iBooks).
 *
 * Positioned in the bottom-right corner, subtly floating above bottom progress bars
 * if enabled.
 */
export default function ChapterPagesLeftPill({
  pagesLeft,
  showBottomBars = false,
  theme = 'dark',
  className = '',
  t,
}) {
  if (typeof pagesLeft !== 'number' || isNaN(pagesLeft) || pagesLeft < 0) {
    return null;
  }

  // Format label: e.g. "5 pages left" / "1 page left" / "End of chapter" / "Última página do capítulo"
  let text = '';
  if (t) {
    if (pagesLeft === 0) {
      text = t('lastPageInChapter');
    } else if (pagesLeft === 1) {
      text = t('onePageLeftInChapter');
    } else {
      text = t('pagesLeftInChapter', { count: pagesLeft });
    }
  } else {
    if (pagesLeft === 0) {
      text = 'End of chapter';
    } else if (pagesLeft === 1) {
      text = '1 page left';
    } else {
      text = `${pagesLeft} pages left`;
    }
  }

  // If bottom progress bars are active, float above them (bottom-3 / sm:bottom-4)
  // Otherwise, rest slightly above the edge (bottom-2 / sm:bottom-3)
  const bottomClass = showBottomBars ? 'bottom-3 sm:bottom-4' : 'bottom-2 sm:bottom-3';

  const themeClasses = {
    dark: 'bg-neutral-900/80 text-neutral-300 border-neutral-700/60 shadow-black/40',
    light: 'bg-white/85 text-neutral-600 border-neutral-200/80 shadow-neutral-900/10',
    sepia: 'bg-[#f4ecd8]/90 text-[#7c6a53] border-[#d8c5a0]/80 shadow-[#5f4b32]/10',
  }[theme] || 'bg-neutral-900/80 text-neutral-300 border-neutral-700/60 shadow-black/40';

  return (
    <div
      role="status"
      aria-live="polite"
      data-testid="chapter-pages-left-pill"
      className={`fixed ${bottomClass} right-3 sm:right-5 z-30 pointer-events-none select-none px-2.5 py-1 rounded-full border text-[11px] sm:text-xs font-medium tracking-tight shadow-sm backdrop-blur-md transition-all duration-300 animate-in fade-in ${themeClasses} ${className}`}
    >
      <span>{text}</span>
    </div>
  );
}
