// Normalize wire headers to a lowercase field and an uppercase channel (A–H).
// Each record reports two readings; aggregate their spans by channel parity.
let accepted = 0;
let rejected = 0;
let lowest = 1024;
let highest = -1024;
let evenSpans = 0;
let oddSpans = 0;
let checksum = 0;
let last = "";
for (let n = 0; n < 8192; n++) {
    const field = n % 3 === 0 ? "X-TeMp:" : "x-fLoW:";
    const prefix = n % 17 === 0 ? "X-Témp:" : field;
    const channelBase = n % 5 < 2 ? 65 : 97;
    const wire = prefix + String.fromCharCode(channelBase + (n * 5 + 3) % 8);
    if (/[^\x00-\x7f]/.test(wire)) {
        rejected += 1;
        continue;
    }

    const header = wire.slice(0, 7).toLowerCase() + wire.slice(7, 8).toUpperCase();
    const channel = header.charCodeAt(7) - 65;
    const a = (n * 37 + 11) % 1009 - 504;
    const b = (n * 53 + 23) % 997 - 498;
    const low = Math.min(a, b);
    const high = Math.max(a, b);
    const span = high - low;
    lowest = Math.min(lowest, low);
    highest = Math.max(highest, high);
    if (channel % 2 === 0) {
        evenSpans += span;
    }
    if (channel % 2 === 1) {
        oddSpans += span;
    }
    accepted += 1;
    checksum = (checksum * 31 + 17 * header.charCodeAt(2) + channel + span) % 1000003;
    last = header;
}
console.log(last, accepted, rejected, lowest, highest, evenSpans, oddSpans, checksum);
