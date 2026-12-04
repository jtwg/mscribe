# Code blocks

Each block below should be coloured for its language.

```rust
fn main() {
    let greeting = "hello";
    println!("{greeting}, world"); // a comment
}
```

```python
def area(radius: float) -> float:
    """Circle area."""
    return 3.14159 * radius ** 2
```

```typescript
interface User { id: number; name: string }
const greet = (u: User): string => `Hi ${u.name}`;
```

```javascript
export async function load(url) {
  const res = await fetch(url);
  return res.ok ? res.json() : null;
}
```

```json
{ "name": "mscribe", "version": "0.1.0", "private": true }
```

```yaml
build:
  os: macos
  steps: [checkout, test]
```

```toml
[package]
name = "mscribe"
edition = "2024"
```

```bash
for f in *.md; do
  echo "Found $f"
done
```

```sql
SELECT name, count(*) AS notes
FROM folders WHERE missing = false
GROUP BY name;
```

```go
package main

import "fmt"

func main() { fmt.Println("hello") }
```

```swift
struct Note { let title: String }
print(Note(title: "Hello").title)
```

```html
<p class="note">Hello <strong>there</strong></p>
```

```css
.note { color: #1d4ed8; font-weight: 600; }
```

```csharp
public record Note(string Title);
Console.WriteLine(new Note("Hello").Title);
```

```proto
syntax = "proto3";
message Note { string title = 1; }
```
