import React from 'react'
import { createRoot } from 'react-dom/client'
import { Counter } from './Counter.jsx'

function App() {
  return <><Counter /><Counter /></>
}

createRoot(document.getElementById('root')).render(<App />)
