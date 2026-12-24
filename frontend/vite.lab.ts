import { execFile } from 'node:child_process'
import { defineConfig, mergeConfig } from 'vite'
import base from './vite.config.ts'

export default mergeConfig(base, defineConfig({
  plugins: [{
    name: 'local-daily-lab',
    configureServer(server) {
      server.middlewares.use('/lab-state', (req, res) => {
        const query = new URL(req.url!, 'http://localhost').searchParams
        const rule = query.get('rule') || ''
        const seed = query.get('seed') || ''
        const path = query.get('path') || ''
        if (!/^(standard|exact|carry|alternate|precision)$/.test(rule)
          || !/^\d{1,3}$/.test(seed) || !/^([pd][0-7]{1,8}\.){0,12}$/.test(path)) {
          res.writeHead(400).end()
          return
        }
        execFile('../target/release/examples/daily_lab', [rule, seed, 'browser', path],
          { timeout: 5000 }, (error, stdout) => {
            if (error) return res.writeHead(500).end()
            res.setHeader('Content-Type', 'application/json')
            res.setHeader('Cache-Control', 'no-store')
            res.end(stdout)
          })
      })
    },
  }],
}))
