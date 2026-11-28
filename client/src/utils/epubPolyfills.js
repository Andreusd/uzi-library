import ePub from 'epubjs';
import Section from 'epubjs/lib/section';
import Spine from 'epubjs/lib/spine';

/**
 * Applies defensive polyfills to epubjs to prevent browser-specific exceptions
 * (such as Firefox throwing TypeError: can't access property "writing-mode", this.window.getComputedStyle(...) is null
 * when iframes are hidden, detached, or mid-transition, or unhandled rejection Cannot read properties of undefined (reading 'content')
 * when sections or spines are destroyed while async requests are in-flight).
 */
export function applyEpubPolyfills() {
  if (ePub && ePub.Contents && ePub.Contents.prototype) {
    const proto = ePub.Contents.prototype;

    // 1. writingMode: Guard against null getComputedStyle
    if (typeof proto.writingMode === 'function' && !proto._writingModePatched) {
      const origWritingMode = proto.writingMode;
      proto.writingMode = function (mode) {
        try {
          if (this.window && this.documentElement) {
            const computed = this.window.getComputedStyle ? this.window.getComputedStyle(this.documentElement) : null;
            if (!computed) return '';
          }
          return origWritingMode.call(this, mode) || '';
        } catch {
          return '';
        }
      };
      proto._writingModePatched = true;
    }

    // 2. css: Guard against null getComputedStyle
    if (typeof proto.css === 'function' && !proto._cssPatched) {
      const origCss = proto.css;
      proto.css = function (property, value, priority) {
        try {
          if (!value && this.window && this.content) {
            const computed = this.window.getComputedStyle ? this.window.getComputedStyle(this.content) : null;
            if (!computed) return '';
          }
          return origCss.call(this, property, value, priority);
        } catch {
          return '';
        }
      };
      proto._cssPatched = true;
    }

    // 3. overflow: Guard against null getComputedStyle
    if (typeof proto.overflow === 'function' && !proto._overflowPatched) {
      const origOverflow = proto.overflow;
      proto.overflow = function (overflow) {
        try {
          if (!overflow && this.window && this.documentElement) {
            const computed = this.window.getComputedStyle ? this.window.getComputedStyle(this.documentElement) : null;
            if (!computed) return '';
          }
          return origOverflow.call(this, overflow);
        } catch {
          return '';
        }
      };
      proto._overflowPatched = true;
    }
  }

  const dummyHooks = {
    serialize: { trigger: () => Promise.resolve(), register: () => {}, deregister: () => {}, clear: () => {} },
    content: { trigger: () => Promise.resolve(), register: () => {}, deregister: () => {}, clear: () => {} },
  };

  // 4. Section & Spine: Prevent Uncaught TypeError: Cannot read properties of undefined (reading 'content')
  // when Section.destroy() or Spine.destroy() is invoked while async Section.load() network request is still in-flight
  const SectionClass = Section || (ePub && ePub.Section);
  if (SectionClass && SectionClass.prototype) {
    const sProto = SectionClass.prototype;
    if (typeof sProto.destroy === 'function' && !sProto._destroyPatched) {
      const origDestroy = sProto.destroy;
      sProto.destroy = function () {
        origDestroy.call(this);
        // Replace undefined hooks with no-op dummy hooks so in-flight async loads don't crash
        this.hooks = dummyHooks;
      };
      sProto._destroyPatched = true;
    }
  }

  const SpineClass = Spine || (ePub && ePub.Spine);
  if (SpineClass && SpineClass.prototype) {
    const spProto = SpineClass.prototype;
    if (typeof spProto.destroy === 'function' && !spProto._destroyPatched) {
      const origDestroy = spProto.destroy;
      spProto.destroy = function () {
        origDestroy.call(this);
        this.hooks = dummyHooks;
      };
      spProto._destroyPatched = true;
    }
  }

  // 5. DefaultViewManager: Fix subpixel truncation skipping the last page / end of chapter
  // In epub.js paginated horizontal mode, DefaultViewManager calculates:
  // left = this.container.scrollLeft + this.container.offsetWidth + this.layout.delta;
  // if (left <= this.container.scrollWidth) this.scrollBy(this.layout.delta, 0, true);
  // else next = this.views.last().section.next();
  // Due to fractional pixel rendering (e.g. 100% width, font metrics, subpixel scrollWidth/offsetWidth),
  // on the second-to-last page `left` often exceeds `scrollWidth` by a fraction of a pixel (e.g. 1140.2 vs 1140),
  // causing epub.js to prematurely skip the final page and jump directly to the next chapter.
  if (ePub && ePub.Rendition && ePub.Rendition.prototype && typeof ePub.Rendition.prototype.requireManager === 'function') {
    try {
      const DefaultViewManager = ePub.Rendition.prototype.requireManager.call({}, 'default');
      if (DefaultViewManager && DefaultViewManager.prototype && !DefaultViewManager.prototype._boundaryPaginationPatched) {
        const origNext = DefaultViewManager.prototype.next;
        DefaultViewManager.prototype.next = function () {
          const dir = this.settings?.direction;
          if (this.views?.length && this.isPaginated && this.settings?.axis === 'horizontal' && (!dir || dir === 'ltr') && this.container) {
            this.scrollLeft = this.container.scrollLeft;
            const delta = this.layout?.delta || this.container.offsetWidth;
            const remainingScroll = (this.container.scrollWidth || 0) - (this.container.scrollLeft + this.container.offsetWidth);
            const tolerance = Math.min(20, Math.max(3, delta * 0.15));

            // If there is still unread content beyond tolerance, scroll forward by delta
            if (remainingScroll > tolerance) {
              this.scrollBy(delta, 0, true);
              return;
            }
          }
          return origNext.apply(this, arguments);
        };

        const origPrev = DefaultViewManager.prototype.prev;
        DefaultViewManager.prototype.prev = function () {
          const dir = this.settings?.direction;
          if (this.views?.length && this.isPaginated && this.settings?.axis === 'horizontal' && (!dir || dir === 'ltr') && this.container) {
            this.scrollLeft = this.container.scrollLeft;
            const delta = this.layout?.delta || this.container.offsetWidth;
            const tolerance = Math.min(20, Math.max(3, delta * 0.15));

            // If we are not yet at the very beginning of the section, scroll back by delta
            if (this.container.scrollLeft > tolerance) {
              this.scrollBy(-delta, 0, true);
              return;
            }
          }
          return origPrev.apply(this, arguments);
        };

        DefaultViewManager.prototype._boundaryPaginationPatched = true;
      }
    } catch {}
  }
}

// Auto-apply on import
applyEpubPolyfills();
