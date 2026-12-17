import React, { useState } from 'react';
import { createRoot } from 'react-dom/client';

function Counter() {
  const [count, setCount] = useState(0);
  return (
    <main>
      <h1>Workspace</h1>
      <button onClick={() => setCount((n) => n + 1)}>{count}</button>
      {Array.from({ length: 20 }, (_, i) => (
        <article key={i}>
          <h2>Invoice {i}</h2>
          <p>Payment pending</p>
        </article>
      ))}
    </main>
  );
}

createRoot(document.getElementById('app')).render(<Counter />);
