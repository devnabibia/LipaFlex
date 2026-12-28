package main

import (
	"crypto/sha256"
	"encoding/hex"
	"net/http/httptest"
	"testing"
)

func TestHashUsesSHA256Hex(t *testing.T) {
	got := hash("merchant-secret")
	sum := sha256.Sum256([]byte("merchant-secret"))
	want := hex.EncodeToString(sum[:])
	if got != want {
		t.Fatalf("hash() = %q, want %q", got, want)
	}
	if got == "merchant-secret" {
		t.Fatal("secret must never be stored in plaintext")
	}
}

func TestKenyanPhoneValidation(t *testing.T) {
	valid := []string{"254712345678", "254100000000"}
	for _, phone := range valid {
		if !phoneRe.MatchString(phone) {
			t.Errorf("expected %s to be valid", phone)
		}
	}
	invalid := []string{"0712345678", "+254712345678", "25471234567", "2547123456789", ""}
	for _, phone := range invalid {
		if phoneRe.MatchString(phone) {
			t.Errorf("expected %q to be invalid", phone)
		}
	}
}

func TestReplySetsJSONContentType(t *testing.T) {
	w := httptest.NewRecorder()
	reply(w, 201, map[string]string{"status": "created"})
	if w.Code != 201 {
		t.Fatalf("status = %d, want 201", w.Code)
	}
	if got := w.Header().Get("Content-Type"); got != "application/json" {
		t.Fatalf("content type = %q, want application/json", got)
	}
}
