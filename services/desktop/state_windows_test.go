package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"golang.org/x/sys/windows"
)

func readStateWithoutDeleteSharing(t *testing.T, path string) func() {
	t.Helper()
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		t.Fatal(err)
	}
	handle, err := windows.CreateFile(name, windows.GENERIC_READ, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE, nil, windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		t.Fatal(err)
	}
	closed := false
	closeHandle := func() {
		if !closed {
			closed = true
			if err := windows.CloseHandle(handle); err != nil {
				t.Error(err)
			}
		}
	}
	t.Cleanup(closeHandle)
	return closeHandle
}

func TestStateReaderBlocksDeleteAccess(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	if err := os.WriteFile(path, []byte(`{"pid":1}`), 0600); err != nil {
		t.Fatal(err)
	}
	readStateWithoutDeleteSharing(t, path)
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		t.Fatal(err)
	}
	handle, err := windows.CreateFile(name, windows.DELETE, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE|windows.FILE_SHARE_DELETE, nil, windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if err == nil {
		windows.CloseHandle(handle)
		t.Fatal("reader unexpectedly allowed delete access")
	}
	if !errors.Is(err, windows.ERROR_SHARING_VIOLATION) {
		t.Fatalf("delete-access probe did not identify the sharing conflict: %v", err)
	}
	if !stateDeleteSharingConflict(path) {
		t.Fatal("state probe missed the reader's sharing conflict")
	}
}

func TestStateDeleteProbeDoesNotModifyOrLockState(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	original := []byte(`{"pid":1}`)
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	if stateDeleteSharingConflict(path) || stateDeleteSharingConflict(path+".missing") {
		t.Fatal("state probe reported a sharing conflict without a reader")
	}
	if actual, err := os.ReadFile(path); err != nil || !bytes.Equal(actual, original) {
		t.Fatalf("delete-access probe modified the state: %s, %v", actual, err)
	}
	if err := os.Remove(path); err != nil {
		t.Fatalf("delete-access probe left an open handle: %v", err)
	}
}

func TestWriteStateWaitsForReaderToReleaseReplacement(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	original := []byte(`{"pid":1}`)
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	closeReader := readStateWithoutDeleteSharing(t, path)
	result := make(chan error, 1)
	go func() { result <- writeState(path, map[string]int{"pid": 2}) }()
	select {
	case err := <-result:
		t.Fatalf("state publication ended before its reader closed: %v", err)
	case <-time.After(40 * time.Millisecond):
	}
	if actual, err := os.ReadFile(path); err != nil || !bytes.Equal(actual, original) {
		t.Fatalf("changed the locked state: %s, %v", actual, err)
	}
	closeReader()
	select {
	case err := <-result:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(time.Second):
		t.Fatal("state publication did not finish after the reader closed")
	}
	if actual, err := os.ReadFile(path); err != nil || string(actual) != `{"pid":2}` {
		t.Fatalf("new state was not published: %s, %v", actual, err)
	}
	partials, err := filepath.Glob(filepath.Join(filepath.Dir(path), ".desktop-state-*"))
	if err != nil || len(partials) != 0 {
		t.Fatalf("left temporary state files: %v, %v", partials, err)
	}
}

func TestWriteStateReturnsPersistentSharingFailureWithoutRemovingOldState(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	original := []byte(`{"pid":1}`)
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	readStateWithoutDeleteSharing(t, path)
	started := time.Now()
	err := writeState(path, map[string]int{"pid": 2})
	elapsed := time.Since(started)
	if !errors.Is(err, windows.ERROR_ACCESS_DENIED) {
		t.Fatalf("expected the original Windows rename error, got %v", err)
	}
	if elapsed < 200*time.Millisecond || elapsed > time.Second {
		t.Fatalf("sharing retry did not respect its bounded budget: %s", elapsed)
	}
	if actual, err := os.ReadFile(path); err != nil || !bytes.Equal(actual, original) {
		t.Fatalf("changed the old state on failure: %s, %v", actual, err)
	}
	partials, err := filepath.Glob(filepath.Join(filepath.Dir(path), ".desktop-state-*"))
	if err != nil || len(partials) != 0 {
		t.Fatalf("left temporary state files after failure: %v, %v", partials, err)
	}
}

func TestWriteStateDoesNotRetryReadOnlyReplacementFailure(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	original := []byte(`{"pid":1}`)
	if err := os.WriteFile(path, original, 0400); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := os.Chmod(path, 0600); err != nil {
			t.Error(err)
		}
	})
	if stateDeleteSharingConflict(path) {
		t.Fatal("read-only state was mistaken for a sharing conflict")
	}
	started := time.Now()
	err := writeState(path, map[string]int{"pid": 2})
	if !errors.Is(err, windows.ERROR_ACCESS_DENIED) {
		t.Fatalf("expected the permanent Windows access error, got %v", err)
	}
	if elapsed := time.Since(started); elapsed >= 200*time.Millisecond {
		t.Fatalf("retried a permanent access error: %s, %v", elapsed, err)
	}
	if actual, err := os.ReadFile(path); err != nil || !bytes.Equal(actual, original) {
		t.Fatalf("changed the read-only state on failure: %s, %v", actual, err)
	}
	partials, globErr := filepath.Glob(filepath.Join(filepath.Dir(path), ".desktop-state-*"))
	if globErr != nil || len(partials) != 0 {
		t.Fatalf("left temporary state files after access failure: %v, %v", partials, globErr)
	}
}

func TestWriteStateDoesNotRetryPermanentReplacementFailure(t *testing.T) {
	path := filepath.Join(t.TempDir(), ".desktop-host.json")
	if err := os.Mkdir(path, 0700); err != nil {
		t.Fatal(err)
	}
	started := time.Now()
	err := writeState(path, map[string]int{"pid": 2})
	if err == nil || errors.Is(err, windows.ERROR_SHARING_VIOLATION) || errors.Is(err, windows.ERROR_LOCK_VIOLATION) {
		t.Fatalf("expected a permanent replacement error, got %v", err)
	}
	if elapsed := time.Since(started); elapsed >= 200*time.Millisecond {
		t.Fatalf("retried a permanent replacement error: %s, %v", elapsed, err)
	}
	info, statErr := os.Stat(path)
	if statErr != nil || !info.IsDir() {
		t.Fatalf("changed the blocked destination: %v", statErr)
	}
	partials, globErr := filepath.Glob(filepath.Join(filepath.Dir(path), ".desktop-state-*"))
	if globErr != nil || len(partials) != 0 {
		t.Fatalf("left temporary state files after permanent failure: %v, %v", partials, globErr)
	}
}
