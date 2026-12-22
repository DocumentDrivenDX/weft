"""Comment- and whitespace-insensitive digest of Rust source files."""
import hashlib

NORMALIZATION = 'rust-token-stream/1'
IDENT = set('abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_')


def _raw_string_end(text, i):
    j = i
    while j < len(text) and text[j] == 'r':
        j += 1
    hashes = 0
    while j < len(text) and text[j] == '#':
        hashes += 1
        j += 1
    if j < len(text) and text[j] == '"':
        end = text.find('"' + '#' * hashes, j + 1)
        if end < 0:
            raise ValueError('unterminated raw string')
        return end + 1 + hashes
    return None


def _quoted_end(text, i, quote):
    j = i + 1
    while j < len(text):
        if text[j] == '\\':
            j += 2
        elif text[j] == quote:
            return j + 1
        else:
            j += 1
    raise ValueError('unterminated literal')


def rust_tokens(text):
    tokens, i, n = [], 0, len(text)
    while i < n:
        c = text[i]
        if c.isspace():
            i += 1
        elif text.startswith('//', i):
            end = text.find('\n', i)
            i = n if end < 0 else end
        elif text.startswith('/*', i):
            depth, i = 1, i + 2
            while depth:
                if i >= n:
                    raise ValueError('unterminated block comment')
                if text.startswith('/*', i):
                    depth, i = depth + 1, i + 2
                elif text.startswith('*/', i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
        elif c in IDENT:
            j = i
            while j < n and text[j] in IDENT:
                j += 1
            word = text[i:j]
            if word in ('r', 'br', 'cr') and j < n and text[j] in '#"':
                end = _raw_string_end(text, i)
                if end is None:
                    raise ValueError('malformed raw string')
                tokens.append(text[i:end])
                i = end
            elif word in ('b', 'c') and j < n and text[j] == '"':
                end = _quoted_end(text, j, '"')
                tokens.append(text[i:end])
                i = end
            elif word == 'b' and j < n and text[j] == "'":
                end = _quoted_end(text, j, "'")
                tokens.append(text[i:end])
                i = end
            else:
                tokens.append(word)
                i = j
        elif c == '"':
            end = _quoted_end(text, i, '"')
            tokens.append(text[i:end])
            i = end
        elif c == "'":
            if i + 1 < n and text[i + 1] == '\\':
                end = _quoted_end(text, i, "'")
            elif i + 2 < n and text[i + 2] == "'":
                end = i + 3
            else:
                end = None
            if end is None:
                tokens.append("'")
                i += 1
            else:
                tokens.append(text[i:end])
                i = end
        else:
            tokens.append(c)
            i += 1
    return tokens


def normalized_sha256(path):
    text = path.read_bytes().decode('utf-8')
    return hashlib.sha256(' '.join(rust_tokens(text)).encode('utf-8')).hexdigest()
