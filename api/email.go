package main

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/mail"
	"net/url"
	"os"
	"strings"
	"time"
)

func sendAccountToken(email, purpose, subject, intro string) error {
	key, from, base := os.Getenv("RESEND_API_KEY"), os.Getenv("RESEND_FROM_EMAIL"), strings.TrimRight(os.Getenv("APP_BASE_URL"), "/")
	if key == "" || from == "" || base == "" { return errors.New("email service is not configured") }
	addr, err := mail.ParseAddress(from); if err != nil || addr.Address != from { return errors.New("invalid sender address") }
	var id int64
	if err := db.QueryRow(`SELECT id FROM merchants WHERE email=$1`, email).Scan(&id); err != nil { return err }
	raw := make([]byte, 32); if _, err := rand.Read(raw); err != nil { return err }
	token := hex.EncodeToString(raw); sum := sha256.Sum256([]byte(token))
	if _, err := db.Exec(`INSERT INTO account_tokens(token_hash,merchant_id,purpose,expires_at) VALUES($1,$2,$3,$4)`, hex.EncodeToString(sum[:]), id, purpose, time.Now().Add(30*time.Minute)); err != nil { return err }
	path := "/verify-email?token="; if purpose == "reset" { path = "/reset-password?token=" }
	link := base + path + url.QueryEscape(token)
	body := fmt.Sprintf("<p>%s</p><p><a href=\"%s\">Continue to LipaFlex</a></p><p>This link expires in 30 minutes. If you did not request this, ignore this email.</p>", intro, link)
	payload, _ := json.Marshal(map[string]any{"from":from,"to":[]string{email},"subject":subject,"html":body})
	req, err := http.NewRequest(http.MethodPost,"https://api.resend.com/emails",bytes.NewReader(payload)); if err != nil { return err }
	req.Header.Set("Authorization","Bearer "+key); req.Header.Set("Content-Type","application/json")
	client:=http.Client{Timeout:8*time.Second}; res,err:=client.Do(req); if err!=nil{return err}; defer res.Body.Close()
	if res.StatusCode < 200 || res.StatusCode >= 300 { return fmt.Errorf("email provider returned %s",res.Status) }; return nil
}

func consumeAccountToken(token,purpose string) (int64,error) {
	if len(token)!=64 { return 0, errors.New("invalid token") }
	sum:=sha256.Sum256([]byte(token)); var id int64
	err:=db.QueryRow(`UPDATE account_tokens SET consumed_at=now() WHERE token_hash=$1 AND purpose=$2 AND consumed_at IS NULL AND expires_at>now() RETURNING merchant_id`,hex.EncodeToString(sum[:]),purpose).Scan(&id)
	return id,err
}

func verifyEmail(w http.ResponseWriter,r *http.Request) {
	var in struct{Token string `json:"token"`}
	if json.NewDecoder(r.Body).Decode(&in)!=nil { fail(w,400,"token required");return }
	id,err:=consumeAccountToken(in.Token,"verify"); if err!=nil { fail(w,400,"verification link is invalid or expired");return }
	if _,err=db.Exec(`UPDATE merchants SET email_verified=true WHERE id=$1`,id);err!=nil { fail(w,500,"database error");return }
	reply(w,200,map[string]string{"status":"verified"})
}

func forgotPassword(w http.ResponseWriter,r *http.Request) {
	var in struct{Email string `json:"email"`}
	if json.NewDecoder(r.Body).Decode(&in)!=nil { fail(w,400,"email required");return }
	in.Email=strings.ToLower(strings.TrimSpace(in.Email))
	// Return the same response whether or not the account exists.
	var exists bool
	if db.QueryRow(`SELECT EXISTS(SELECT 1 FROM merchants WHERE email=$1 AND email_verified=true)`,in.Email).Scan(&exists)!=nil { fail(w,500,"database error");return }
	if exists { _=sendAccountToken(in.Email,"reset","Reset your LipaFlex password","A password reset was requested for your merchant account.") }
	reply(w,200,map[string]string{"status":"if the account exists, a reset link has been sent"})
}

func resetPassword(w http.ResponseWriter,r *http.Request) {
	var in struct{Token string `json:"token"`;Password string `json:"password"`}
	if json.NewDecoder(r.Body).Decode(&in)!=nil || !validPassword(in.Password) { fail(w,400,"token and a password of 10 to 128 characters are required");return }
	id,err:=consumeAccountToken(in.Token,"reset");if err!=nil { fail(w,400,"reset link is invalid or expired");return }
	tx,err:=db.Begin();if err!=nil { fail(w,500,"database error");return };defer tx.Rollback()
	if _,err=tx.Exec(`UPDATE merchants SET password_hash=$2 WHERE id=$1`,id,hashPassword(in.Password));err==nil { _,err=tx.Exec(`DELETE FROM merchant_sessions WHERE merchant_id=$1`,id) }
	if err!=nil || tx.Commit()!=nil { fail(w,500,"database error");return }
	reply(w,200,map[string]string{"status":"password_reset"})
}
