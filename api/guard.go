package main

import (
	"log"
	"net"
	"net/http"
	"strings"
	"sync"
	"time"
)

const maxFailures = 10 // wrong keys per address per minute

var (
	gmu      sync.Mutex
	failures = map[string]int{}
	window   time.Time
)

// clientIP trusts only the last forwarded address, which our own proxy (Caddy) sets.
func clientIP(r *http.Request) string {
	if f := r.Header.Get("X-Forwarded-For"); f != "" {
		parts := strings.Split(f, ",")
		return strings.TrimSpace(parts[len(parts)-1])
	}
	host, _, _ := net.SplitHostPort(r.RemoteAddr)
	return host
}

type recorder struct {
	http.ResponseWriter
	code int
}

func (r *recorder) WriteHeader(c int) { r.code = c; r.ResponseWriter.WriteHeader(c) }

// guard rate limits failed logins and records every change attempt.
func guard(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.Header().Set("X-Frame-Options", "DENY")
		w.Header().Set("Referrer-Policy", "no-referrer")
		w.Header().Set("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
		w.Header().Set("Content-Security-Policy", "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'")
		ip := clientIP(r)
		gmu.Lock()
		if time.Since(window) > time.Minute {
			window, failures = time.Now(), map[string]int{}
		}
		blocked := failures[ip] >= maxFailures
		gmu.Unlock()
		if blocked {
			fail(w, 429, "too many failed attempts, wait a minute")
			return
		}
		rec := &recorder{w, 200}
		next.ServeHTTP(rec, r)
		if rec.code == 401 {
			gmu.Lock()
			failures[ip]++
			gmu.Unlock()
		}
		if r.Method == http.MethodPost {
			actor := ""
			if k := r.Header.Get("X-API-Key"); k != "" {
				actor = hash(k)[:12] // fingerprint, never the key itself
			} else if c, err := r.Cookie(sessionCookie); err == nil {
				actor = hash(c.Value)[:12]
			}
			if _, err := db.Exec(`INSERT INTO audit (ip, actor, path, status) VALUES ($1,$2,$3,$4)`, ip, actor, r.URL.Path, rec.code); err != nil {
				log.Print("audit: ", err)
			}
		}
	})
}
