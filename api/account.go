package main

import (
	"crypto/hmac"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/http"
	"net/mail"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	sessionCookie = "lipaflex_session"
	sessionTTL    = 12 * time.Hour
	pbkdf2Iter    = 600_000
	maxSignups    = 5 // per address per hour
)

// pbkdf2SHA256 derives a 32-byte key (RFC 8018, one output block).
func pbkdf2SHA256(password, salt []byte, iter int) []byte {
	mac := hmac.New(sha256.New, password)
	mac.Write(salt)
	binary.Write(mac, binary.BigEndian, uint32(1))
	u := mac.Sum(nil)
	out := append([]byte(nil), u...)
	for i := 1; i < iter; i++ {
		mac.Reset()
		mac.Write(u)
		u = mac.Sum(u[:0])
		for j := range out {
			out[j] ^= u[j]
		}
	}
	return out
}

func randomHex(n int) string {
	b := make([]byte, n)
	if _, err := rand.Read(b); err != nil {
		panic(err) // no safe way to continue without randomness
	}
	return hex.EncodeToString(b)
}

func hashPassword(password string) string {
	salt := randomHex(16)
	return fmt.Sprintf("%d$%s$%x", pbkdf2Iter, salt, pbkdf2SHA256([]byte(password), []byte(salt), pbkdf2Iter))
}

func checkPassword(stored, password string) bool {
	parts := strings.Split(stored, "$")
	if len(parts) != 3 {
		return false
	}
	iter, err := strconv.Atoi(parts[0])
	if err != nil || iter < 1 {
		return false
	}
	want, err := hex.DecodeString(parts[2])
	return err == nil && subtle.ConstantTimeCompare(want, pbkdf2SHA256([]byte(password), []byte(parts[1]), iter)) == 1
}

// dummyHash keeps the response time the same when an email is unknown.
var dummyHash = sync.OnceValue(func() string { return hashPassword(randomHex(16)) })

type credentials struct {
	Name     string `json:"name"`
	Email    string `json:"email"`
	Password string `json:"password"`
}

func readCredentials(r *http.Request) (credentials, bool) {
	var in credentials
	ok := json.NewDecoder(r.Body).Decode(&in) == nil
	in.Email = strings.ToLower(strings.TrimSpace(in.Email))
	in.Name = strings.TrimSpace(in.Name)
	return in, ok
}

func validEmail(s string) bool {
	a, err := mail.ParseAddress(s)
	return err == nil && a.Address == s && len(s) <= 254
}

func validPassword(s string) bool { return len(s) >= 10 && len(s) <= 128 }

// sameOrigin rejects browser requests sent from another site.
func sameOrigin(r *http.Request) bool {
	origin := r.Header.Get("Origin")
	if origin == "" {
		return true
	}
	u, err := url.Parse(origin)
	return err == nil && u.Host == r.Host
}

// public wraps endpoints that need no sign-in.
func public(next http.HandlerFunc) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		if !sameOrigin(r) {
			fail(w, 403, "cross-site request refused")
			return
		}
		r.Body = http.MaxBytesReader(w, r.Body, 4096)
		next(w, r)
	}
}

var (
	smu          sync.Mutex
	signups      = map[string]int{}
	signupWindow time.Time
)

func allowSignup(ip string) bool {
	smu.Lock()
	defer smu.Unlock()
	if time.Since(signupWindow) > time.Hour {
		signupWindow, signups = time.Now(), map[string]int{}
	}
	signups[ip]++
	return signups[ip] <= maxSignups
}

// register creates a shop that stays pending until an admin approves it.
func register(w http.ResponseWriter, r *http.Request) {
	if !allowSignup(clientIP(r)) {
		fail(w, 429, "too many sign-ups, try again later")
		return
	}
	in, ok := readCredentials(r)
	if !ok || in.Name == "" || len(in.Name) > 100 || !validEmail(in.Email) || !validPassword(in.Password) {
		fail(w, 400, "shop name, valid email and a password of 10 to 128 characters are required")
		return
	}
	// Fail before creating an account when email delivery is not configured.
	if os.Getenv("RESEND_API_KEY") == "" || os.Getenv("RESEND_FROM_EMAIL") == "" || os.Getenv("APP_BASE_URL") == "" {
		fail(w, 503, "merchant email is temporarily unavailable; try again later")
		return
	}
	// The API key stays unknown until the merchant generates one.
	res, err := db.Exec(`INSERT INTO merchants (name, key_hash, email, password_hash, status, email_verified)
		VALUES ($1,$2,$3,$4,'pending',false) ON CONFLICT DO NOTHING`, in.Name, hash(randomHex(24)), in.Email, hashPassword(in.Password))
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "that email is already registered")
		return
	}
	if err := sendAccountToken(in.Email, "verify", "Verify your LipaFlex merchant email", "Confirm your email address to complete registration."); err != nil {
		fail(w, 503, "account created, but verification email could not be sent; contact support")
		return
	}
	reply(w, 201, map[string]string{"status": "verification_sent"})
}

func setSessionCookie(w http.ResponseWriter, r *http.Request, value string, maxAge int) {
	http.SetCookie(w, &http.Cookie{Name: sessionCookie, Value: value, Path: "/", MaxAge: maxAge, HttpOnly: true,
		SameSite: http.SameSiteStrictMode, Secure: r.TLS != nil || r.Header.Get("X-Forwarded-Proto") == "https"})
}

func startSession(w http.ResponseWriter, r *http.Request, merchantID int64) bool {
	token := randomHex(32)
	if _, err := db.Exec(`INSERT INTO merchant_sessions (token_hash, merchant_id, expires_at)
		VALUES ($1,$2,$3)`, hash(token), merchantID, time.Now().Add(sessionTTL)); err != nil {
		return false
	}
	setSessionCookie(w, r, token, int(sessionTTL.Seconds()))
	return true
}

func login(w http.ResponseWriter, r *http.Request) {
	in, ok := readCredentials(r)
	if !ok || len(in.Password) > 128 {
		fail(w, 400, "email and password required")
		return
	}
	var id int64
	var stored, status string
	var verified bool
	err := db.QueryRow(`SELECT id, password_hash, status, email_verified FROM merchants WHERE email = $1`, in.Email).Scan(&id, &stored, &status, &verified)
	if err != nil {
		stored = dummyHash()
	}
	if !checkPassword(stored, in.Password) || err != nil {
		fail(w, 401, "wrong email or password")
		return
	}
	if !verified {
		fail(w, 403, "verify your email before signing in")
		return
	}
	if status != "active" {
		fail(w, 403, "this account is "+status)
		return
	}
	if !startSession(w, r, id) {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]string{"status": "signed_in"})
}

func logout(w http.ResponseWriter, r *http.Request) {
	if c, err := r.Cookie(sessionCookie); err == nil {
		if _, err := db.Exec(`DELETE FROM merchant_sessions WHERE token_hash = $1`, hash(c.Value)); err != nil {
			fail(w, 500, "database error")
			return
		}
	}
	setSessionCookie(w, r, "", -1)
	reply(w, 200, map[string]string{"status": "signed_out"})
}

func me(w http.ResponseWriter, _ *http.Request, merchantID int64) {
	var name, email string
	if db.QueryRow(`SELECT name, coalesce(email,'') FROM merchants WHERE id = $1`, merchantID).Scan(&name, &email) != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]string{"name": name, "email": email})
}

// addCredentials gives a merchant that only has an API key an email sign-in.
func addCredentials(w http.ResponseWriter, r *http.Request, merchantID int64) {
	in, ok := readCredentials(r)
	if !ok || !validEmail(in.Email) || !validPassword(in.Password) {
		fail(w, 400, "valid email and a password of 10 to 128 characters are required")
		return
	}
	res, err := db.Exec(`UPDATE merchants SET email = $2, password_hash = $3 WHERE id = $1 AND email IS NULL`,
		merchantID, in.Email, hashPassword(in.Password))
	if err != nil {
		fail(w, 409, "that email cannot be used")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "this shop already has an email sign-in")
		return
	}
	reply(w, 200, map[string]string{"status": "saved"})
}

func passwordMatches(merchantID int64, password string) bool {
	var stored string
	return len(password) <= 128 &&
		db.QueryRow(`SELECT password_hash FROM merchants WHERE id = $1`, merchantID).Scan(&stored) == nil &&
		checkPassword(stored, password)
}

// changePassword signs out every session, then starts a fresh one.
func changePassword(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Current string `json:"current_password"`
		New     string `json:"new_password"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || !validPassword(in.New) {
		fail(w, 400, "the new password needs 10 to 128 characters")
		return
	}
	// 403, not 401: the caller is signed in.
	if !passwordMatches(merchantID, in.Current) {
		fail(w, 403, "current password is wrong")
		return
	}
	newHash := hashPassword(in.New)
	tx, err := db.Begin()
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer tx.Rollback()
	_, err = tx.Exec(`UPDATE merchants SET password_hash = $2 WHERE id = $1`, merchantID, newHash)
	if err == nil {
		_, err = tx.Exec(`DELETE FROM merchant_sessions WHERE merchant_id = $1`, merchantID)
	}
	if err != nil || tx.Commit() != nil || !startSession(w, r, merchantID) {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]string{"status": "changed"})
}

// rotateKey replaces the API key. The old key stops working at once.
func rotateKey(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Password string `json:"password"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || !passwordMatches(merchantID, in.Password) {
		fail(w, 403, "password is wrong")
		return
	}
	key := randomHex(24)
	if _, err := db.Exec(`UPDATE merchants SET key_hash = $2 WHERE id = $1`, merchantID, hash(key)); err != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]string{"api_key": key})
}

func listMerchants(w http.ResponseWriter, _ *http.Request) {
	rows, err := db.Query(`SELECT id, name, coalesce(email,''), status FROM merchants ORDER BY id DESC LIMIT 200`)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer rows.Close()
	list := []map[string]any{}
	for rows.Next() {
		var id int64
		var name, email, status string
		if rows.Scan(&id, &name, &email, &status) != nil {
			fail(w, 500, "database error")
			return
		}
		list = append(list, map[string]any{"id": id, "name": name, "email": email, "status": status})
	}
	if rows.Err() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, list)
}

// setStatus approves or suspends a shop. Suspending also ends its sessions.
func setStatus(status string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		id, err := strconv.ParseInt(r.PathValue("id"), 10, 64)
		if err != nil {
			fail(w, 404, "no such merchant")
			return
		}
		res, err := db.Exec(`UPDATE merchants SET status = $2 WHERE id = $1`, id, status)
		if err != nil {
			fail(w, 500, "database error")
			return
		}
		if n, _ := res.RowsAffected(); n != 1 {
			fail(w, 404, "no such merchant")
			return
		}
		if status != "active" {
			if _, err := db.Exec(`DELETE FROM merchant_sessions WHERE merchant_id = $1`, id); err != nil {
				fail(w, 500, "database error")
				return
			}
		}
		reply(w, 200, map[string]string{"status": status})
	}
}

func resendVerification(w http.ResponseWriter,r *http.Request) {
	var in struct{Email string `json:"email"`}
	if json.NewDecoder(r.Body).Decode(&in)!=nil { fail(w,400,"email required");return }
	in.Email=strings.ToLower(strings.TrimSpace(in.Email))
	var verified bool
	err:=db.QueryRow(`SELECT email_verified FROM merchants WHERE email=$1`,in.Email).Scan(&verified)
	if err==nil && !verified { _=sendAccountToken(in.Email,"verify","Verify your LipaFlex merchant email","Confirm your email address to complete registration.") }
	reply(w,200,map[string]string{"status":"if verification is required, a link has been sent"})
}
