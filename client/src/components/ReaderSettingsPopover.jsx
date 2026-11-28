import React from 'react';
import { SlidersHorizontal, X, ZoomIn, ZoomOut, Palette, Type, ChevronDown, BookOpen } from 'lucide-react';
import { useI18n } from '../i18n';
import { EPUB_FONTS } from '../utils/epubThemeUtils';

function ToggleItem({
  title,
  description,
  checked,
  onChange,
  theme = 'dark',
  nested = false,
}) {
  const isDark = theme === 'dark';
  const isSepia = theme === 'sepia';

  const hoverBg = isDark ? 'hover:bg-neutral-800/60' : isSepia ? 'hover:bg-[#efe0c2]/60' : 'hover:bg-neutral-100';
  const titleColor = isDark
    ? 'text-neutral-100 group-hover:text-amber-300'
    : isSepia
    ? 'text-[#292014] group-hover:text-amber-700'
    : 'text-neutral-900 group-hover:text-amber-600';
  const descColor = isDark ? 'text-neutral-300' : isSepia ? 'text-[#7c6a53]' : 'text-neutral-500';
  const toggleOffBg = isDark ? 'bg-neutral-800 border-neutral-700' : 'bg-neutral-300 border-neutral-300';

  return (
    <label 
      className={`flex items-start justify-between gap-3 p-2.5 rounded-xl transition-colors cursor-pointer group ${nested ? 'pl-6' : ''} ${hoverBg}`}
      onClick={(e) => e.stopPropagation()}
      onTouchStart={(e) => e.stopPropagation()}
      onTouchMove={(e) => e.stopPropagation()}
      onTouchEnd={(e) => e.stopPropagation()}
    >
      <div className="min-w-0 flex-1">
        <span className={`text-xs font-semibold block transition-colors ${titleColor}`}>
          {title}
        </span>
        {description && (
          <span className={`text-[11px] leading-snug block mt-0.5 ${descColor}`}>
            {description}
          </span>
        )}
      </div>
      <div className="relative inline-flex items-center cursor-pointer shrink-0 mt-0.5">
        <input
          type="checkbox"
          checked={Boolean(checked)}
          onChange={onChange}
          className="sr-only peer"
        />
        <div className={`w-9 h-5 ${toggleOffBg} border peer-focus:outline-none rounded-full peer peer-checked:after:translate-x-full peer-checked:after:border-white after:content-[''] after:absolute after:top-[2px] after:left-[2px] after:bg-white after:border-gray-300 after:border after:rounded-full after:h-4 after:w-4 after:transition-all peer-checked:bg-amber-500 peer-checked:border-amber-500`}></div>
      </div>
    </label>
  );
}

/**
 * Shared modal popover for Reader Settings in PDF and EPUB viewers.
 */
export default function ReaderSettingsPopover({
  isOpen,
  onClose,
  theme = 'dark',
  invertColors,
  // Universal settings
  showBottomProgress,
  toggleBottomProgress,
  showChapterProgress,
  toggleChapterProgress,
  showPagesUntilNextChapter,
  togglePagesUntilNextChapter,
  trackpadSwipeEnabled,
  toggleTrackpadSwipe,
  floatingButtonsEnabled,
  toggleFloatingButtons,
  upDownFlipEnabled,
  toggleUpDownFlip,
  mouseWheelFlipEnabled,
  toggleMouseWheelFlip,
  chapterScrollModeEnabled,
  toggleChapterScrollMode,
  singlePageEnabled,
  toggleSinglePage,
  epubReadingMode,
  changeEpubReadingMode,
  // PDF-specific settings
  centerVertically,
  toggleCenterVertically,
  isDualPage,
  toggleDualPage,
  dualCoverStandalone,
  toggleDualCover,
  bookTextureEnabled,
  toggleBookTexture,
  isContinuous,
  toggleScrollMode,
  continuousPageSpacing,
  toggleContinuousPageSpacing,
  // Header pin
  headerPinned,
  toggleHeaderPinned,
  // Fullscreen
  isFullscreen,
  toggleFullscreen,
  // Font & Theme controls (for EPUB & quick mobile access)
  fontSize,
  changeFontSize,
  resetFontSize,
  fontFamily,
  changeFontFamily,
  applyTheme,
  // Zoom controls (for PDF & quick mobile access)
  zoomScale,
  handleZoomIn,
  handleZoomOut,
  handleResetZoom,
  fitWidth,
}) {
  const { t, lang } = useI18n();

  if (!isOpen) return null;

  // Resolve active theme string
  const resolvedTheme = typeof invertColors === 'boolean'
    ? (invertColors ? 'dark' : 'light')
    : theme;

  const isDark = resolvedTheme === 'dark';
  const isSepia = resolvedTheme === 'sepia';

  const containerTheme = isDark
    ? 'bg-neutral-900 border-neutral-700 shadow-2xl shadow-black/80 text-neutral-100'
    : isSepia
    ? 'bg-[#fbf0d9] border-[#d8c5a0] shadow-2xl shadow-neutral-900/15 text-[#292014]'
    : 'bg-white border-neutral-200 shadow-2xl shadow-neutral-900/15 text-neutral-800';

  const headerBorder = isDark ? 'border-neutral-800' : isSepia ? 'border-[#d8c5a0]' : 'border-neutral-200';
  const headerTitle = isDark ? 'text-neutral-100' : isSepia ? 'text-[#292014]' : 'text-neutral-900';
  const closeBtn = isDark
    ? 'text-neutral-400 hover:text-neutral-200 hover:bg-neutral-800'
    : isSepia
    ? 'text-[#7c6a53] hover:text-[#292014] hover:bg-[#efe0c2]'
    : 'text-neutral-500 hover:text-neutral-800 hover:bg-neutral-100';

  // On mobile screens (<640px / sm), dual page mode is physically rendered as single page,
  // so dual page option is hidden to avoid redundant / ineffective options.
  const isMobileScreen = typeof window !== 'undefined' && window.innerWidth < 640;

  return (
    <>
      <div
        data-popover-backdrop="true"
        className="fixed inset-0 z-40 bg-transparent"
        onClick={onClose}
        onTouchEnd={(e) => {
          e.preventDefault();
          e.stopPropagation();
          onClose?.();
        }}
      />
      <div 
        role="dialog"
        aria-modal="true"
        data-reader-settings="true"
        className={`absolute right-0 top-full mt-2 w-72 sm:w-80 max-w-[calc(100vw-1.5rem)] max-h-[calc(100vh-5.5rem)] flex flex-col rounded-2xl p-3.5 z-50 text-left select-none animate-in fade-in zoom-in-95 duration-150 border ${containerTheme}`}
        onClick={(e) => e.stopPropagation()}
        onTouchStart={(e) => e.stopPropagation()}
        onTouchMove={(e) => e.stopPropagation()}
        onTouchEnd={(e) => e.stopPropagation()}
      >
        <div className={`flex items-center justify-between pb-2.5 mb-2.5 border-b shrink-0 ${headerBorder}`}>
          <div className="flex items-center gap-2">
            <SlidersHorizontal className="w-4 h-4 text-amber-500" />
            <h3 className={`text-xs font-bold uppercase tracking-wider ${headerTitle}`}>
              {t('readerSettings')}
            </h3>
          </div>
          <button
            type="button"
            onClick={onClose}
            className={`p-1 rounded-md transition cursor-pointer ${closeBtn}`}
            aria-label={t('close')}
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>

        <div className="space-y-1.5 reader-settings-scroll flex-1 pr-1 overflow-y-auto">
          {/* Font Size (EPUB) */}
          {changeFontSize && (
            <div className={`p-2.5 rounded-xl border mb-2 flex items-center justify-between ${
              isDark ? 'bg-neutral-800/40 border-neutral-700/60' : isSepia ? 'bg-[#efe0c2]/40 border-[#e5d5b5]' : 'bg-neutral-100 border-neutral-200'
            }`}>
              <span className={`text-xs font-semibold ${headerTitle}`}>
                {t('fontSize') || 'Font Size'}
              </span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => changeFontSize(-10)}
                  className={`p-1.5 rounded-lg transition cursor-pointer ${closeBtn}`}
                  title={t('decreaseFontSize')}
                >
                  <ZoomOut className="w-4 h-4" />
                </button>
                <button
                  type="button"
                  onClick={resetFontSize}
                  className="px-2 py-0.5 text-xs font-mono font-bold rounded-lg transition cursor-pointer text-amber-500 hover:text-amber-400"
                  title={t('resetFontSize')}
                >
                  {fontSize}%
                </button>
                <button
                  type="button"
                  onClick={() => changeFontSize(10)}
                  className={`p-1.5 rounded-lg transition cursor-pointer ${closeBtn}`}
                  title={t('increaseFontSize')}
                >
                  <ZoomIn className="w-4 h-4" />
                </button>
              </div>
            </div>
          )}

          {/* Font Family (EPUB) */}
          {changeFontFamily && (
            <div className={`p-2.5 rounded-xl border mb-2 flex items-center justify-between gap-3 ${
              isDark ? 'bg-neutral-800/40 border-neutral-700/60' : isSepia ? 'bg-[#efe0c2]/40 border-[#e5d5b5]' : 'bg-neutral-100 border-neutral-200'
            }`}>
              <div className="flex items-center gap-1.5 shrink-0">
                <Type className="w-3.5 h-3.5 text-amber-500" />
                <span className={`text-xs font-semibold ${headerTitle}`}>
                  {t('fontFamily') || 'Font Family'}
                </span>
              </div>
              <div className="relative min-w-0 flex-1 max-w-[170px] sm:max-w-[190px]">
                <select
                  value={fontFamily || 'default'}
                  onChange={(e) => changeFontFamily(e.target.value)}
                  className={`w-full py-1.5 pl-2.5 pr-7 text-xs rounded-lg border appearance-none font-medium cursor-pointer transition-colors focus:outline-none focus:ring-1 focus:ring-amber-500 truncate ${
                    isDark
                      ? 'bg-neutral-800 border-neutral-700 text-neutral-100 hover:bg-neutral-700'
                      : isSepia
                      ? 'bg-[#efe0c2] border-[#d8c5a0] text-[#292014] hover:bg-[#e4d2b0]'
                      : 'bg-white border-neutral-300 text-neutral-800 hover:bg-neutral-50'
                  }`}
                  style={{
                    fontFamily: (EPUB_FONTS.find(f => f.id === (fontFamily || 'default'))?.fontFamily) || undefined
                  }}
                  aria-label={t('fontFamily') || 'Font Family'}
                >
                  {EPUB_FONTS.map(font => {
                    const label = lang === 'pt' ? font.labelPt : font.labelEn;
                    return (
                      <option
                        key={font.id}
                        value={font.id}
                        style={font.fontFamily ? { fontFamily: font.fontFamily } : undefined}
                        className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                      >
                        {label}
                      </option>
                    );
                  })}
                </select>
                <ChevronDown className={`w-3.5 h-3.5 absolute right-2 top-1/2 -translate-y-1/2 pointer-events-none ${
                  isDark ? 'text-neutral-400' : isSepia ? 'text-[#7c6a53]' : 'text-neutral-500'
                }`} />
              </div>
            </div>
          )}

          {/* Theme Selector (EPUB) */}
          {applyTheme && (
            <div className={`p-2.5 rounded-xl border mb-2 flex items-center justify-between gap-3 ${
              isDark ? 'bg-neutral-800/40 border-neutral-700/60' : isSepia ? 'bg-[#efe0c2]/40 border-[#e5d5b5]' : 'bg-neutral-100 border-neutral-200'
            }`}>
              <div className="flex items-center gap-1.5 shrink-0">
                <Palette className="w-3.5 h-3.5 text-amber-500" />
                <span className={`text-xs font-semibold ${headerTitle}`}>
                  {t('theme') || 'Theme'}
                </span>
              </div>
              <div className="relative min-w-0 flex-1 max-w-[170px] sm:max-w-[190px]">
                <select
                  value={resolvedTheme}
                  onChange={(e) => applyTheme(e.target.value)}
                  className={`w-full py-1.5 pl-2.5 pr-7 text-xs rounded-lg border appearance-none font-medium cursor-pointer transition-colors focus:outline-none focus:ring-1 focus:ring-amber-500 truncate ${
                    isDark
                      ? 'bg-neutral-800 border-neutral-700 text-neutral-100 hover:bg-neutral-700'
                      : isSepia
                      ? 'bg-[#efe0c2] border-[#d8c5a0] text-[#292014] hover:bg-[#e4d2b0]'
                      : 'bg-white border-neutral-300 text-neutral-800 hover:bg-neutral-50'
                  }`}
                  aria-label={t('theme') || 'Theme'}
                >
                  <option
                    value="dark"
                    className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                  >
                    {t('darkMode') || 'Dark'}
                  </option>
                  <option
                    value="sepia"
                    className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                  >
                    {t('sepia') || 'Sepia'}
                  </option>
                  <option
                    value="light"
                    className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                  >
                    {t('lightMode') || 'Light'}
                  </option>
                </select>
                <ChevronDown className={`w-3.5 h-3.5 absolute right-2 top-1/2 -translate-y-1/2 pointer-events-none ${
                  isDark ? 'text-neutral-400' : isSepia ? 'text-[#7c6a53]' : 'text-neutral-500'
                }`} />
              </div>
            </div>
          )}

          {/* Reading Mode (EPUB: Dual Page, Single Page, Chapter Scroll) */}
          {changeEpubReadingMode && (
            <div className={`p-2.5 rounded-xl border mb-2 flex items-center justify-between gap-3 ${
              isDark ? 'bg-neutral-800/40 border-neutral-700/60' : isSepia ? 'bg-[#efe0c2]/40 border-[#e5d5b5]' : 'bg-neutral-100 border-neutral-200'
            }`}>
              <div className="flex items-center gap-1.5 shrink-0">
                <BookOpen className="w-3.5 h-3.5 text-amber-500" />
                <span className={`text-xs font-semibold ${headerTitle}`}>
                  {t('readingMode') || 'Reading Mode'}
                </span>
              </div>
              <div className="relative min-w-0 flex-1 max-w-[170px] sm:max-w-[190px]">
                <select
                  value={epubReadingMode || (chapterScrollModeEnabled ? 'chapterScroll' : singlePageEnabled ? 'single' : 'dual')}
                  onChange={(e) => changeEpubReadingMode(e.target.value)}
                  className={`w-full py-1.5 pl-2.5 pr-7 text-xs rounded-lg border appearance-none font-medium cursor-pointer transition-colors focus:outline-none focus:ring-1 focus:ring-amber-500 truncate ${
                    isDark
                      ? 'bg-neutral-800 border-neutral-700 text-neutral-100 hover:bg-neutral-700'
                      : isSepia
                      ? 'bg-[#efe0c2] border-[#d8c5a0] text-[#292014] hover:bg-[#e4d2b0]'
                      : 'bg-white border-neutral-300 text-neutral-800 hover:bg-neutral-50'
                  }`}
                  aria-label={t('readingMode') || 'Reading Mode'}
                >
                  {!isMobileScreen && (
                    <option
                      value="dual"
                      className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                    >
                      {t('readingModeDual') || 'Dual Page'}
                    </option>
                  )}
                  <option
                    value="single"
                    className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                  >
                    {t('readingModeSingle') || 'Single Page'}
                  </option>
                  <option
                    value="chapterScroll"
                    className={isDark ? 'bg-neutral-900 text-neutral-100' : isSepia ? 'bg-[#fbf0d9] text-[#292014]' : 'bg-white text-neutral-800'}
                  >
                    {t('readingModeChapterScroll') || 'Chapter Scroll'}
                  </option>
                </select>
                <ChevronDown className={`w-3.5 h-3.5 absolute right-2 top-1/2 -translate-y-1/2 pointer-events-none ${
                  isDark ? 'text-neutral-400' : isSepia ? 'text-[#7c6a53]' : 'text-neutral-500'
                }`} />
              </div>
            </div>
          )}

          {/* Up/Down Arrow Page Flip (Sub-option of Chapter Scroll Mode in EPUB) */}
          {((changeEpubReadingMode && (epubReadingMode === 'chapterScroll' || (!epubReadingMode && chapterScrollModeEnabled))) ||
            (!changeEpubReadingMode && (Boolean(toggleChapterScrollMode ? chapterScrollModeEnabled : true)))) && toggleUpDownFlip && (
            <ToggleItem
              title={t('upDownPageFlip')}
              description={t('upDownPageFlipDesc')}
              checked={upDownFlipEnabled}
              onChange={toggleUpDownFlip}
              theme={resolvedTheme}
              nested={Boolean(changeEpubReadingMode || toggleChapterScrollMode)}
            />
          )}

          {/* Mouse Wheel Page Flip (Sub-option of Dual and Single Page Modes in EPUB) */}
          {((changeEpubReadingMode && (epubReadingMode === 'dual' || epubReadingMode === 'single' || (!epubReadingMode && !chapterScrollModeEnabled))) ||
            (!changeEpubReadingMode && !chapterScrollModeEnabled)) && toggleMouseWheelFlip && (
            <ToggleItem
              title={t('mouseWheelPageFlip')}
              description={t('mouseWheelPageFlipDesc')}
              checked={mouseWheelFlipEnabled}
              onChange={toggleMouseWheelFlip}
              theme={resolvedTheme}
              nested={Boolean(changeEpubReadingMode || toggleSinglePage || toggleChapterScrollMode)}
            />
          )}

          {/* Zoom (PDF) */}
          {handleZoomIn && handleZoomOut && (
            <div className={`p-2.5 rounded-xl border mb-2 flex items-center justify-between ${
              isDark ? 'bg-neutral-800/40 border-neutral-700/60' : 'bg-neutral-100 border-neutral-200'
            }`}>
              <span className={`text-xs font-semibold ${headerTitle}`}>
                {t('zoom') || 'Zoom'}
              </span>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => handleZoomOut()}
                  className={`p-1.5 rounded-lg transition cursor-pointer ${closeBtn}`}
                  title={t('zoomOutTitle')}
                >
                  <ZoomOut className="w-4 h-4" />
                </button>
                {handleResetZoom && (
                  <button
                    type="button"
                    onClick={handleResetZoom}
                    className="px-2 py-0.5 text-xs font-mono font-bold rounded-lg text-amber-500 hover:text-amber-400"
                    title={t('resetWidthTitle')}
                  >
                    {zoomScale ? `${Math.round(zoomScale * 100)}%` : '100%'}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => handleZoomIn()}
                  className={`p-1.5 rounded-lg transition cursor-pointer ${closeBtn}`}
                  title={t('zoomInTitle')}
                >
                  <ZoomIn className="w-4 h-4" />
                </button>
                {fitWidth && (
                  <button
                    type="button"
                    onClick={() => fitWidth()}
                    className="px-2 py-1 text-[11px] font-medium rounded-lg bg-amber-500/15 border border-amber-500/30 text-amber-400 hover:bg-amber-500/25 ml-1"
                    title={t('fitWidth')}
                  >
                    {t('fitWidth')}
                  </button>
                )}
              </div>
            </div>
          )}
          {/* Center Page Vertically (PDF) */}
          {toggleCenterVertically && (
            <ToggleItem
              title={t('centerPageVertically')}
              description={t('centerPageVerticallyDesc')}
              checked={centerVertically}
              onChange={toggleCenterVertically}
              theme={resolvedTheme}
            />
          )}

          {/* Bottom Progress Bar (Total Book) */}
          {toggleBottomProgress && (
            <ToggleItem
              title={t('bookProgressBar') || t('bottomProgressBar')}
              description={t('bookProgressBarDesc') || t('bottomProgressBarDesc')}
              checked={showBottomProgress}
              onChange={toggleBottomProgress}
              theme={resolvedTheme}
            />
          )}

          {/* Chapter Progress Bar */}
          {toggleChapterProgress && (
            <ToggleItem
              title={t('chapterProgressBar')}
              description={t('chapterProgressBarDesc')}
              checked={showChapterProgress}
              onChange={toggleChapterProgress}
              theme={resolvedTheme}
            />
          )}

          {/* Pages Until Next Chapter (iBooks style indicator) */}
          {togglePagesUntilNextChapter && (
            <ToggleItem
              title={t('pagesUntilNextChapter')}
              description={t('pagesUntilNextChapterDesc')}
              checked={showPagesUntilNextChapter}
              onChange={togglePagesUntilNextChapter}
              theme={resolvedTheme}
            />
          )}

          {/* Trackpad Swipe */}
          {toggleTrackpadSwipe && (
            <ToggleItem
              title={t('trackpadSwipeNavigation')}
              description={t('trackpadSwipeDesc')}
              checked={trackpadSwipeEnabled}
              onChange={toggleTrackpadSwipe}
              theme={resolvedTheme}
            />
          )}

          {/* Floating Navigation Buttons */}
          {toggleFloatingButtons && (
            <ToggleItem
              title={t('floatingSideButtons')}
              description={t('floatingSideButtonsDesc')}
              checked={floatingButtonsEnabled}
              onChange={toggleFloatingButtons}
              theme={resolvedTheme}
            />
          )}

          {/* Legacy fallback if changeEpubReadingMode is not provided */}
          {!changeEpubReadingMode && toggleChapterScrollMode && (
            <ToggleItem
              title={t('chapterScrollMode')}
              description={t('chapterScrollModeDesc')}
              checked={chapterScrollModeEnabled}
              onChange={toggleChapterScrollMode}
              theme={resolvedTheme}
            />
          )}

          {!changeEpubReadingMode && !chapterScrollModeEnabled && toggleSinglePage && (
            <ToggleItem
              title={t('singlePageSetting')}
              description={t('singlePageSettingDesc')}
              checked={singlePageEnabled}
              onChange={toggleSinglePage}
              theme={resolvedTheme}
            />
          )}

          {/* Dual Page Mode (PDF) - Hidden on mobile screens where display is strictly single page */}
          {!isMobileScreen && toggleDualPage && (
            <ToggleItem
              title={t('dualPageSetting')}
              description={t('dualPageSettingDesc')}
              checked={isDualPage}
              onChange={toggleDualPage}
              theme={resolvedTheme}
            />
          )}

          {/* Dual Cover Standalone (PDF) */}
          {!isMobileScreen && isDualPage && toggleDualCover && (
            <ToggleItem
              title={t('dualCoverStandalone')}
              description={t('dualCoverStandaloneDesc')}
              checked={dualCoverStandalone}
              onChange={toggleDualCover}
              theme={resolvedTheme}
              nested
            />
          )}

          {/* Paper Texture (PDF) */}
          {toggleBookTexture && (
            <ToggleItem
              title={t('bookTexture')}
              description={t('bookTextureDesc')}
              checked={bookTextureEnabled}
              onChange={toggleBookTexture}
              theme={resolvedTheme}
            />
          )}

          {/* Continuous Scroll Mode (PDF) */}
          {toggleScrollMode && (
            <ToggleItem
              title={t('verticalScrollMode')}
              description={t('verticalScrollDesc')}
              checked={isContinuous}
              onChange={toggleScrollMode}
              theme={resolvedTheme}
            />
          )}

          {/* Continuous Page Spacing (PDF) */}
          {isContinuous && toggleContinuousPageSpacing && (
            <ToggleItem
              title={t('continuousPageSpacing')}
              description={t('continuousPageSpacingDesc')}
              checked={continuousPageSpacing}
              onChange={toggleContinuousPageSpacing}
              theme={resolvedTheme}
              nested
            />
          )}

          {/* Header Pin Toggle */}
          {toggleHeaderPinned && (
            <ToggleItem
              title={t('keepHeaderPinned')}
              description={t('keepHeaderPinnedDesc')}
              checked={headerPinned}
              onChange={toggleHeaderPinned}
              theme={resolvedTheme}
            />
          )}

          {/* Fullscreen Mode */}
          {toggleFullscreen && (
            <ToggleItem
              title={t('fullscreenTitle')}
              description={t('fullscreenDesc')}
              checked={isFullscreen}
              onChange={toggleFullscreen}
              theme={resolvedTheme}
            />
          )}
        </div>
      </div>
    </>
  );
}
