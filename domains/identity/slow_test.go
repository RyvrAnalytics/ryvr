package identity

import (
	"testing"
	"time"
)

func TestPasswordChecksWaitTheirTurn(t *testing.T) {
	for range cap(slow) {
		slow <- struct{}{}
	}
	done := make(chan struct{})
	go func() {
		User{}.CheckPassword("x")
		close(done)
	}()
	select {
	case <-done:
		t.Error("a check did not wait")
	case <-time.After(1500 * time.Millisecond):
	}
	for range cap(slow) {
		<-slow
	}
	<-done
}
