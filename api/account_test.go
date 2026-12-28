package main

import (
	"encoding/hex"
	"net/http/httptest"
	"testing"
)

func TestPBKDF2KnownVector(t *testing.T) {
	got := hex.EncodeToString(pbkdf2SHA256([]byte("password"), []byte("salt"), 4096))
	want := "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
	if got != want {
		t.Fatalf("got %s", got)
	}
}

func TestPasswordHash(t *testing.T) {
	h := hashPassword("correct horse battery")
	if !checkPassword(h, "correct horse battery") || checkPassword(h, "wrong password!") || checkPassword("", "") {
		t.Fatal("password check failed")
	}
}

func TestSameOrigin(t *testing.T) {
	r := httptest.NewRequest("POST", "http://shop.test/auth/login", nil)
	if !sameOrigin(r) {
		t.Fatal("no Origin should pass")
	}
	r.Header.Set("Origin", "https://evil.test")
	if sameOrigin(r) {
		t.Fatal("foreign Origin should fail")
	}
}

func TestOwed(t *testing.T) {
	if owed("declined", 100, 0) != 0 || owed("cancelled", 100, 10) != 0 || owed("active", 100, 10) != 90 {
		t.Fatal("wrong balance")
	}
}
