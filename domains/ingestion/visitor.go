// Package ingestion is the domain that turns tracker hits into event rows.
package ingestion

import (
	"crypto/sha256"
	"encoding/hex"
	"strconv"
)

// visitorID hashes with the day's salt, so a visitor cannot be followed across days.
// It keeps 60 bits, which fits the event store's UInt64 and matches ryvr-php.
func visitorID(salt, siteID, ip, userAgent string) string {
	sum := sha256.Sum256([]byte(salt + "|" + siteID + "|" + ip + "|" + userAgent))
	n, _ := strconv.ParseUint(hex.EncodeToString(sum[:])[:15], 16, 64)
	return strconv.FormatUint(n, 10)
}
