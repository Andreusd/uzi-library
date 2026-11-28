import React from 'react';
import { describe, it, expect, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import ChapterPagesLeftPill from '../components/ChapterPagesLeftPill';

describe('ChapterPagesLeftPill component', () => {
  it('renders nothing when pagesLeft is null or undefined', () => {
    const { container: c1 } = render(<ChapterPagesLeftPill pagesLeft={null} />);
    expect(c1.firstChild).toBeNull();

    const { container: c2 } = render(<ChapterPagesLeftPill pagesLeft={undefined} />);
    expect(c2.firstChild).toBeNull();
  });

  it('renders plural pages left format', () => {
    const t = vi.fn((key, params) => `${params.count} pages left`);
    render(<ChapterPagesLeftPill pagesLeft={5} t={t} />);

    expect(screen.getByText('5 pages left')).toBeInTheDocument();
  });

  it('renders singular 1 page left format', () => {
    const t = vi.fn((key) => (key === 'onePageLeftInChapter' ? '1 page left' : key));
    render(<ChapterPagesLeftPill pagesLeft={1} t={t} />);

    expect(screen.getByText('1 page left')).toBeInTheDocument();
  });

  it('renders end of chapter / last page label when 0 pages left', () => {
    const t = vi.fn((key) => (key === 'lastPageInChapter' ? 'Last page of chapter' : key));
    render(<ChapterPagesLeftPill pagesLeft={0} t={t} />);

    expect(screen.getByText('Last page of chapter')).toBeInTheDocument();
  });

  it('adjusts bottom offset when showBottomBars is enabled', () => {
    const { container: cWithBars } = render(
      <ChapterPagesLeftPill pagesLeft={3} showBottomBars={true} />
    );
    const pillWithBars = cWithBars.querySelector('[data-testid="chapter-pages-left-pill"]');
    expect(pillWithBars.className).toContain('bottom-3 sm:bottom-4');

    const { container: cNoBars } = render(
      <ChapterPagesLeftPill pagesLeft={3} showBottomBars={false} />
    );
    const pillNoBars = cNoBars.querySelector('[data-testid="chapter-pages-left-pill"]');
    expect(pillNoBars.className).toContain('bottom-2 sm:bottom-3');
  });

  it('renders with theme classes for dark, sepia, and light', () => {
    const { rerender } = render(<ChapterPagesLeftPill pagesLeft={4} theme="dark" />);
    let pill = screen.getByTestId('chapter-pages-left-pill');
    expect(pill.className).toContain('bg-neutral-900/80');

    rerender(<ChapterPagesLeftPill pagesLeft={4} theme="sepia" />);
    pill = screen.getByTestId('chapter-pages-left-pill');
    expect(pill.className).toContain('bg-[#f4ecd8]/90');

    rerender(<ChapterPagesLeftPill pagesLeft={4} theme="light" />);
    pill = screen.getByTestId('chapter-pages-left-pill');
    expect(pill.className).toContain('bg-white/85');
  });
});
