package main

import (
	"os"

	"golang.org/x/sys/windows"
)

// lock takes the folder's lock, held until the process ends.
func lock(path string) (*os.File, error) {
	file, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	var whole windows.Overlapped
	err = windows.LockFileEx(
		windows.Handle(file.Fd()),
		windows.LOCKFILE_EXCLUSIVE_LOCK|windows.LOCKFILE_FAIL_IMMEDIATELY,
		0, 1, 0, &whole,
	)
	if err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}
