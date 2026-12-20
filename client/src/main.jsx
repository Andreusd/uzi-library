import './pdfjs-init.js';
import { setupFetchInterceptor } from './api.js';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './index.css';
import App from './App.jsx';
import PinGate from './components/PinGate.jsx';
import GlobalErrorBoundary from './components/GlobalErrorBoundary.jsx';
import { initGlobalErrorHandlers } from './services/errorLogger.js';
import { I18nProvider } from './i18n';
import { SettingsProvider } from './contexts/SettingsContext.jsx';

setupFetchInterceptor();
initGlobalErrorHandlers();

// Register Service Worker for PWA offline caching
if (typeof window !== 'undefined' && 'serviceWorker' in navigator) {
  window.addEventListener('load', () => {
    navigator.serviceWorker.register('/sw.js').catch((err) => {
      console.warn('Service Worker registration skipped:', err);
    });
  });
}

createRoot(document.getElementById('root')).render(
  <StrictMode>
    <GlobalErrorBoundary>
      <SettingsProvider>
        <I18nProvider>
          <PinGate>
            <App />
          </PinGate>
        </I18nProvider>
      </SettingsProvider>
    </GlobalErrorBoundary>
  </StrictMode>,
);
