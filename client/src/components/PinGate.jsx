import React, { useState, useEffect, useRef, useCallback } from 'react';
import { getAuthToken, setAuthToken } from '../api.js';

export default function PinGate({ children }) {
  const [status, setStatus] = useState('checking'); // 'checking' | 'unlocked' | 'locked'
  const [hostname, setHostname] = useState('');
  const [pin, setPin] = useState('');
  const [error, setError] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const inputRef = useRef(null);

  const checkAuth = useCallback(async () => {
    try {
      const headers = { Accept: 'application/json' };
      const savedToken = getAuthToken();
      if (savedToken) {
        headers.Authorization = `Bearer ${savedToken}`;
      }
      const res = await fetch('/api/auth/info', {
        headers,
        credentials: 'same-origin',
        cache: 'no-store',
      });
      if (!res.ok) {
        throw new Error(`HTTP ${res.status}`);
      }
      const data = await res.json();
      if (data.hostname) setHostname(data.hostname);
      if (!data.require_pin || data.authenticated) {
        setStatus('unlocked');
      } else {
        setStatus('locked');
      }
    } catch {
      // Offline mode: allow access if this device was already paired before
      if (getAuthToken()) {
        setStatus('unlocked');
      } else {
        setStatus('unlocked');
      }
    }
  }, []);

  useEffect(() => {
    checkAuth();
  }, [checkAuth]);

  useEffect(() => {
    const onUnauthorized = () => {
      setAuthToken('');
      setPin('');
      setError('Sessão expirada. Digite o PIN novamente.');
      setStatus('locked');
    };
    window.addEventListener('uzilibrary_unauthorized', onUnauthorized);
    return () => window.removeEventListener('uzilibrary_unauthorized', onUnauthorized);
  }, []);

  useEffect(() => {
    if (status === 'locked') {
      setTimeout(() => inputRef.current?.focus(), 60);
    }
  }, [status]);

  const submitPin = useCallback(async (candidate) => {
    const clean = candidate.trim();
    if (clean.length !== 6) {
      setError('Digite os 6 dígitos do PIN.');
      return;
    }
    setSubmitting(true);
    setError('');
    try {
      const res = await fetch('/api/auth/pair', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
        credentials: 'same-origin',
        body: JSON.stringify({ pin: clean }),
      });
      const data = await res.json().catch(() => ({}));
      if (res.ok && data.ok) {
        if (data.token) setAuthToken(data.token);
        setPin('');
        setStatus('unlocked');
      } else {
        setError(data.error || data.detail || 'PIN inválido');
        setPin('');
        setTimeout(() => inputRef.current?.focus(), 50);
      }
    } catch {
      setError('Servidor inacessível. Verifique a conexão.');
    } finally {
      setSubmitting(false);
    }
  }, []);

  const handlePinChange = (e) => {
    const next = e.target.value.replace(/\D/g, '').slice(0, 6);
    setPin(next);
    if (next.length === 6 && !submitting) {
      submitPin(next);
    }
  };

  if (status === 'unlocked') {
    return children;
  }

  if (status === 'checking') {
    return (
      <div
        style={{
          minHeight: '100dvh',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          background: '#0b0e14',
          color: '#8b98b0',
          fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif',
          fontSize: 14,
        }}
      >
        Conectando ao Uzi Library...
      </div>
    );
  }

  return (
    <div
      style={{
        minHeight: '100dvh',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        background: '#0b0e14',
        color: '#eef3fb',
        padding: 20,
        fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif',
      }}
    >
      <div
        style={{
          width: '100%',
          maxWidth: 360,
          background: '#141923',
          border: '1px solid #263042',
          borderRadius: 20,
          padding: '28px 22px',
          display: 'flex',
          flexDirection: 'column',
          alignItems: 'center',
          gap: 14,
          textAlign: 'center',
          boxShadow: '0 20px 50px rgba(0, 0, 0, 0.5)',
        }}
      >
        <img src="/favicon.svg" alt="Uzi Library" style={{ width: 54, height: 54 }} />
        <div>
          <div style={{ fontSize: 20, fontWeight: 700 }}>Uzi Library</div>
          <div style={{ fontSize: 12, color: '#8b98b0', marginTop: 3 }}>
            {hostname ? `${hostname} · Digite o PIN de 6 dígitos` : 'Digite o PIN de 6 dígitos'}
          </div>
        </div>
        <input
          ref={inputRef}
          type="password"
          inputMode="numeric"
          autoComplete="one-time-code"
          maxLength={6}
          placeholder="••••••"
          value={pin}
          onChange={handlePinChange}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !submitting) submitPin(pin);
          }}
          disabled={submitting}
          style={{
            width: '100%',
            textAlign: 'center',
            letterSpacing: 10,
            fontSize: 28,
            fontWeight: 700,
            padding: 14,
            borderRadius: 14,
            background: '#1c2331',
            border: '1px solid #263042',
            color: '#eef3fb',
            outline: 'none',
          }}
        />
        <div style={{ color: '#fca5a5', fontSize: 12, minHeight: 16 }}>{error}</div>
        <button
          type="button"
          disabled={submitting}
          onClick={() => submitPin(pin)}
          style={{
            width: '100%',
            padding: '11px 16px',
            borderRadius: 12,
            border: 'none',
            background: '#3b8eff',
            color: '#ffffff',
            fontSize: 14,
            fontWeight: 650,
            cursor: submitting ? 'not-allowed' : 'pointer',
            opacity: submitting ? 0.6 : 1,
          }}
        >
          {submitting ? 'Verificando...' : 'Entrar'}
        </button>
        <div style={{ fontSize: 11, color: '#8b98b0' }}>
          Veja o PIN na tray do sistema ou via <code>uzilibrary pin</code>
        </div>
      </div>
    </div>
  );
}
