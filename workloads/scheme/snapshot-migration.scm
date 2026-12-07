(define (run version items)
  (if (= version 2)
      items
      (map (lambda (row)
             (let ((worker (car row))
                   (job (car (cdr row)))
                   (stock (car (cdr (cdr row)))))
               (list worker job stock
                     (if (string=? job "0") "none" "normal"))))
           items)))
